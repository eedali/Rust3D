//! Writes glTF 2.0: the scene as game engines and viewers want it. Movement is sampled, so constraints, drivers and
//! inverse kinematics arrive as plain keys.
use crate::common::{Look, Map, Space, Take, look_of};
use anyhow::{Context, Result, bail, ensure};
use glam::{Mat4, Quat, Vec2, Vec3};
use r3d_core::{AnimData, Camera, CameraKind, DataKind, DataRef, Document, Id, Light, LightKind, Material, Mesh, Object, Value, attr, decompose};
use r3d_eval::{Evaluator, Moment, Options};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};
use std::path::Path;

pub struct Settings {
	pub take: Take,
	pub animation: bool,
	pub tolerance: f32,
	pub lights: bool,
	pub cameras: bool,
	pub scale: f32,
	pub jpeg: bool,
	pub max_picture: u32,
	/// for writers of other formats: no surfaces and pictures, the meshes as they are
	pub plain: bool,
	/// for writers of other formats: Z stays up
	pub z_up: bool,
}
/// A mesh of the package with its polygons, in our axes.
pub struct Body {
	pub mesh: Mesh,
	pub normals: Vec<Vec3>,
	pub materials: Vec<Option<Id<Material>>>,
	/// joint number of the skin per vertex group
	pub joints: Vec<(String, u16)>,
	/// name, value, movement of every vertex
	pub keys: Vec<(String, f32, Vec<Vec3>)>,
}
/// The scene in the words of glTF, before it becomes a file.
pub struct Package {
	pub json: Json,
	pub bin: Vec<u8>,
	pub report: Report,
	/// by number of the mesh
	pub bodies: Vec<Body>,
	/// objects behind the nodes; None for bones and copies
	pub objects: Vec<Option<Id<Object>>>,
	pub space: Space,
}
#[derive(Default)]
pub struct Report {
	pub nodes: usize,
	pub triangles: usize,
	pub animations: usize,
	pub notes: Vec<String>,
}
#[derive(Default)]
struct Out {
	bin: Vec<u8>,
	views: Vec<Json>,
	accessors: Vec<Json>,
	nodes: Vec<Json>,
	meshes: Vec<Json>,
	materials: Vec<Json>,
	textures: Vec<Json>,
	images: Vec<Json>,
	samplers: Vec<Json>,
	cameras: Vec<Json>,
	lights: Vec<Json>,
	skins: Vec<Json>,
	animations: Vec<Json>,
	used: std::collections::BTreeSet<&'static str>,
	pictures: FxHashMap<String, usize>,
	surfaces: FxHashMap<(Id<Material>, Vec<String>, bool), usize>,
	report: Report,
	bodies: Vec<Body>,
}
/// Something that has a place: an object or a bone of one.
#[derive(Clone)]
struct Place {
	object: Id<Object>,
	bone: Option<String>,
	parent: Option<usize>,
	/// ours to theirs: lights and cameras look along another axis
	after: Mat4,
	node: usize,
}

impl Out {
	fn view(&mut self, b: &[u8], target: Option<u32>) -> usize {
		self.bin.resize(self.bin.len().next_multiple_of(4), 0);
		let mut v = json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": b.len() });
		if let Some(t) = target {
			v["target"] = t.into();
		}
		self.bin.extend_from_slice(b);
		self.views.push(v);
		self.views.len() - 1
	}
	fn floats(&mut self, f: &[f32], comps: usize, ty: &str, target: Option<u32>, bounds: bool) -> usize {
		let b: Vec<u8> = f.iter().flat_map(|v| v.to_le_bytes()).collect();
		let v = self.view(&b, target);
		let mut a = json!({ "bufferView": v, "componentType": 5126, "count": f.len() / comps, "type": ty });
		if bounds && !f.is_empty() {
			let m = |g: fn(f32, f32) -> f32, s: f32| (0..comps).map(|c| f.iter().skip(c).step_by(comps).fold(s, |a, b| g(a, *b))).collect::<Vec<f32>>();
			a["min"] = json!(m(f32::min, f32::INFINITY));
			a["max"] = json!(m(f32::max, f32::NEG_INFINITY));
		}
		self.accessors.push(a);
		self.accessors.len() - 1
	}
	fn vec3s(&mut self, v: &[Vec3], bounds: bool) -> usize {
		let f: Vec<f32> = v.iter().flat_map(|v| v.to_array()).collect();
		self.floats(&f, 3, "VEC3", Some(34962), bounds)
	}
	fn note(&mut self, s: String) {
		if !self.report.notes.contains(&s) {
			self.report.notes.push(s);
		}
	}

	// ---- surfaces
	fn picture(&mut self, key: String, w: u32, h: u32, rgba: Vec<u8>, name: &str, m: &Map, set: &Settings) -> Result<usize> {
		let key = format!("{key}|{}|{}", m.extension, m.closest);
		if let Some(t) = self.pictures.get(&key) {
			return Ok(*t);
		}
		let (mut w, mut h, mut rgba) = (w, h, rgba);
		if set.max_picture > 0 && w.max(h) > set.max_picture {
			let k = set.max_picture as f32 / w.max(h) as f32;
			let (a, b) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
			let i = image::RgbaImage::from_raw(w, h, rgba).context("picture")?;
			rgba = image::imageops::resize(&i, a, b, image::imageops::FilterType::Triangle).into_raw();
			(w, h) = (a, b);
		}
		let opaque = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
		let (b, mime) = if set.jpeg && opaque {
			let rgb: Vec<u8> = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
			let mut b = Vec::new();
			image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 92).encode(&rgb, w, h, image::ExtendedColorType::Rgb8)?;
			(b, "image/jpeg")
		} else {
			(crate::common::png(w, h, &rgba)?, "image/png")
		};
		let v = self.view(&b, None);
		self.images.push(json!({ "bufferView": v, "mimeType": mime, "name": name }));
		let wrap = match m.extension { "extend" => 33071, "mirror" => 33648, _ => 10497 };
		let s = json!({ "magFilter": if m.closest { 9728 } else { 9729 }, "minFilter": if m.closest { 9984 } else { 9987 }, "wrapS": wrap, "wrapT": wrap });
		let k = self.samplers.iter().position(|x| *x == s).unwrap_or_else(|| {
			self.samplers.push(s);
			self.samplers.len() - 1
		});
		self.textures.push(json!({ "sampler": k, "source": self.images.len() - 1 }));
		self.pictures.insert(key, self.textures.len() - 1);
		Ok(self.textures.len() - 1)
	}
	/// Where a texture lies on the surface.
	fn info(&mut self, t: usize, m: &Map, uvs: &[String]) -> Json {
		let mut j = json!({ "index": t });
		let set = if m.uv.is_empty() { 0 } else { uvs.iter().position(|u| *u == m.uv).unwrap_or(0) };
		if set > 0 {
			j["texCoord"] = set.into();
		}
		if m.offset != Vec2::ZERO || m.scale != Vec2::ONE || m.rotation != 0.0 {
			let (s, c) = m.rotation.sin_cos();
			self.used.insert("KHR_texture_transform");
			j["extensions"] = json!({ "KHR_texture_transform": { "offset": [m.offset.x - s * m.scale.y, 1.0 - m.offset.y - c * m.scale.y], "rotation": m.rotation, "scale": [m.scale.x, m.scale.y] } });
		}
		j
	}
	/// One picture out of channels of others: `of[c]` fills channel c, or the constant does.
	fn packed(&mut self, doc: &Document, of: [Option<&Map>; 4], or: [u8; 4], set: &Settings) -> Result<Option<(usize, Map)>> {
		let Some(first) = of.iter().flatten().next() else { return Ok(None) };
		let first: Map = (*first).clone();
		let mut src: Vec<Option<(u32, u32, Vec<u8>, usize)>> = Vec::new();
		let mut key = String::new();
		for (c, m) in of.iter().enumerate() {
			src.push(match m {
				Some(m) => {
					let (w, h, b) = crate::common::pixels(doc.images.get(m.image).context("a picture is missing")?)?;
					let from = match m.channel { "g" => 1, "b" => 2, "a" => 3, "r" => 0, _ => if c < 3 && of[0].is_some_and(|o| o.image == m.image && o.channel.is_empty()) { c } else { 0 } };
					key += &format!("{}.{from}/", m.image.idx);
					Some((w, h, b, from))
				}
				None => {
					key += &format!("={}/", or[c]);
					None
				}
			});
		}
		let (w, h) = src.iter().flatten().fold((1, 1), |a, s| (a.0.max(s.0), a.1.max(s.1)));
		// already packed that way: no need to touch the pixels
		let mut out = Vec::with_capacity((w * h * 4) as usize);
		for y in 0..h {
			for x in 0..w {
				for (c, s) in src.iter().enumerate() {
					out.push(match s {
						Some((sw, sh, b, k)) => b[((y * sh / h * sw + x * sw / w) * 4) as usize + k],
						None => or[c],
					});
				}
			}
		}
		let name = crate::common::stem(Path::new(&doc.images.get(first.image).unwrap().name));
		Ok(Some((self.picture(key, w, h, out, &name, &first, set)?, first)))
	}
	fn surface(&mut self, doc: &Document, id: Id<Material>, uvs: &[String], colors: bool, set: &Settings) -> Result<usize> {
		let key = (id, uvs.to_vec(), colors);
		if let Some(m) = self.surfaces.get(&key) {
			return Ok(*m);
		}
		let l: Look = look_of(doc, id);
		if let Some(m) = doc.materials.get(id)
			&& !["bsdf_principled", "emission"].iter().any(|k| m.nodes.by_kind(k).is_some())
			&& !m.nodes.nodes.is_empty()
		{
			self.note(format!("material '{}': its nodes cannot be written, so it gets its viewport colour, metal and roughness. Bake it to pictures for the full look", l.name));
		}
		let get = |n: &str| l.maps.iter().find(|m| m.input == n);
		let mut pbr = json!({});
		let (base, alpha) = (get("Base Color"), get("Alpha"));
		let t = self.packed(doc, [base, base, base, alpha], [255; 4], set)?;
		let tint = base.map_or(l.base.truncate(), |b| b.factor.truncate());
		pbr["baseColorFactor"] = json!([tint.x, tint.y, tint.z, alpha.map_or(l.base.w, |a| a.factor.x)]);
		if let Some((t, m)) = t {
			pbr["baseColorTexture"] = self.info(t, &m, uvs);
		}
		let (me, ro) = (get("Metallic"), get("Roughness"));
		pbr["metallicFactor"] = json!(me.map_or(l.metallic, |m| m.factor.x));
		pbr["roughnessFactor"] = json!(ro.map_or(l.roughness, |m| m.factor.x));
		if let Some((t, m)) = self.packed(doc, [None, ro, me, None], [255; 4], set)? {
			pbr["metallicRoughnessTexture"] = self.info(t, &m, uvs);
		}
		let mut j = json!({ "name": l.name, "pbrMetallicRoughness": pbr, "doubleSided": l.double_sided });
		let mut ext = serde_json::Map::new();
		if let Some(n) = get("Normal")
			&& let Some((t, m)) = self.packed(doc, [Some(n), Some(&Map { channel: "g", ..n.clone() }), Some(&Map { channel: "b", ..n.clone() }), None], [255; 4], set)?
		{
			let mut i = self.info(t, &m, uvs);
			if l.normal_strength != 1.0 {
				i["scale"] = json!(l.normal_strength);
			}
			j["normalTexture"] = i;
		}
		if l.emission.max_element() > 0.0 || get("Emission Color").is_some() {
			let e = get("Emission Color").map_or(l.emission, |m| m.factor.truncate());
			let k = l.emission_strength * e.max_element().max(1.0);
			let e = e / e.max_element().max(1.0);
			// up to one it fits into the colour itself
			let (e, k) = if k <= 1.0 { (e * k, 1.0) } else { (e, k) };
			j["emissiveFactor"] = json!(e.to_array());
			if k > 1.0 {
				ext.insert("KHR_materials_emissive_strength".into(), json!({ "emissiveStrength": k }));
				self.used.insert("KHR_materials_emissive_strength");
			}
			if let Some((t, m)) = self.packed(doc, [get("Emission Color"), get("Emission Color"), get("Emission Color"), None], [255; 4], set)? {
				j["emissiveTexture"] = self.info(t, &m, uvs);
			}
		}
		if let Some(c) = l.clip {
			j["alphaMode"] = "MASK".into();
			j["alphaCutoff"] = json!(c);
		} else if l.blend {
			j["alphaMode"] = "BLEND".into();
		}
		if l.unlit {
			ext.insert("KHR_materials_unlit".into(), json!({}));
			self.used.insert("KHR_materials_unlit");
		} else {
			if (l.ior - 1.5).abs() > 1e-4 && l.metallic < 1.0 {
				ext.insert("KHR_materials_ior".into(), json!({ "ior": l.ior }));
				self.used.insert("KHR_materials_ior");
			}
			if (l.specular - 0.5).abs() > 1e-4 {
				ext.insert("KHR_materials_specular".into(), json!({ "specularFactor": (l.specular * 2.0).min(1.0) }));
				self.used.insert("KHR_materials_specular");
			}
			if l.transmission > 0.0 || get("Transmission Weight").is_some() {
				let mut t = json!({ "transmissionFactor": get("Transmission Weight").map_or(l.transmission, |m| m.factor.x) });
				if let Some((k, m)) = self.packed(doc, [get("Transmission Weight"), None, None, None], [255; 4], set)? {
					t["transmissionTexture"] = self.info(k, &m, uvs);
				}
				ext.insert("KHR_materials_transmission".into(), t);
				self.used.insert("KHR_materials_transmission");
			}
			if l.coat > 0.0 || get("Coat Weight").is_some() {
				let mut t = json!({ "clearcoatFactor": get("Coat Weight").map_or(l.coat, |m| m.factor.x), "clearcoatRoughnessFactor": get("Coat Roughness").map_or(l.coat_roughness, |m| m.factor.x) });
				if let Some((k, m)) = self.packed(doc, [get("Coat Weight"), get("Coat Roughness"), None, None], [255; 4], set)? {
					let i = self.info(k, &m, uvs);
					if get("Coat Weight").is_some() {
						t["clearcoatTexture"] = i.clone();
					}
					if get("Coat Roughness").is_some() {
						t["clearcoatRoughnessTexture"] = i;
					}
				}
				ext.insert("KHR_materials_clearcoat".into(), t);
				self.used.insert("KHR_materials_clearcoat");
			}
			if l.sheen.max_element() > 0.0 {
				ext.insert("KHR_materials_sheen".into(), json!({ "sheenColorFactor": l.sheen.to_array(), "sheenRoughnessFactor": l.sheen_roughness }));
				self.used.insert("KHR_materials_sheen");
			}
			if l.anisotropy > 0.0 {
				ext.insert("KHR_materials_anisotropy".into(), json!({ "anisotropyStrength": l.anisotropy }));
				self.used.insert("KHR_materials_anisotropy");
			}
		}
		if !ext.is_empty() {
			j["extensions"] = Json::Object(ext);
		}
		self.materials.push(j);
		self.surfaces.insert(key, self.materials.len() - 1);
		Ok(self.materials.len() - 1)
	}
}

/// A mesh with what the format needs besides its faces.
struct Shape<'a> {
	mesh: &'a Mesh,
	/// the mesh before modifiers, for its shape keys
	keys: Option<&'a Mesh>,
	materials: Vec<Option<Id<Material>>>,
	/// joint number per vertex group
	joints: Vec<(String, u16)>,
	neutral: u16,
	colors: bool,
}
fn write_mesh(o: &mut Out, doc: &Document, sp: &Space, name: &str, s: &Shape, set: &Settings) -> Result<Option<usize>> {
	let m = s.mesh;
	let normals = r3d_geom::normals::corner_normals(m).unwrap_or_else(|| (0..m.faces()).flat_map(|f| std::iter::repeat_n(m.face_normal(f), m.face_range(f).len())).collect());
	let mut names = m.uv_names();
	if let Some(k) = names.iter().position(|n| *n == m.active_uv) {
		names[..=k].rotate_right(1);
	}
	names.truncate(4);
	let uvs: Vec<_> = names.iter().filter_map(|n| m.vec2s(n)).filter(|u| u.len() == m.corners()).collect();
	let col = m.attrs.get(if m.active_color.is_empty() { attr::COLOR } else { &m.active_color }).filter(|_| s.colors);
	let groups: Vec<_> = s.joints.iter().filter_map(|(g, j)| Some((m.group(g)?, *j))).collect();
	// ---- triangles by material
	let slots = m.ints(attr::MATERIAL);
	let count = slots.map_or(1, |s| s.iter().max().copied().unwrap_or(0).max(0) as usize + 1);
	let mut tris: Vec<Vec<[u32; 3]>> = vec![Vec::new(); count];
	m.triangulate(|f, t| tris[slots.map_or(0, |s| s[f].max(0) as usize)].push(t));
	let keys: Vec<(&str, f32, Vec<Vec3>, Vec<Vec3>)> = s.keys.filter(|k| k.shape_keys.len() > 1 && k.verts() == m.verts() && k.corner_verts.len() == m.corner_verts.len()).map_or(vec![], |k| {
		k.shape_keys[1..].iter().filter(|x| !x.mute).map(|x| {
			let from = k.shape_keys.iter().find(|r| r.name == x.relative_to).unwrap_or(&k.shape_keys[0]);
			let d: Vec<Vec3> = x.positions.iter().zip(from.positions.iter()).map(|(a, b)| *a - *b).collect();
			let mut moved = m.clone();
			moved.positions = m.positions.iter().zip(&d).map(|(a, b)| *a + *b).collect::<Vec<_>>().into();
			let n = r3d_geom::normals::corner_normals(&moved).unwrap_or_else(|| (0..m.faces()).flat_map(|f| std::iter::repeat_n(moved.face_normal(f), m.face_range(f).len())).collect());
			(x.name.as_str(), x.value, d, n)
		}).collect()
	});
	let mut prims = Vec::new();
	if set.plain {
		if m.faces() == 0 {
			return Ok(None);
		}
		o.report.triangles += tris.iter().map(Vec::len).sum::<usize>();
		o.bodies.push(Body { mesh: m.clone(), normals, materials: s.materials.clone(), joints: s.joints.clone(), keys: keys.iter().map(|k| (k.0.to_string(), k.1, k.2.clone())).collect() });
		let mut j = json!({ "name": name });
		if !keys.is_empty() {
			j["weights"] = json!(keys.iter().map(|k| k.1).collect::<Vec<_>>());
		}
		o.meshes.push(j);
		return Ok(Some(o.meshes.len() - 1));
	}
	for (slot, t) in tris.iter().enumerate().filter(|t| !t.1.is_empty()) {
		// ---- a vertex for every different corner
		let mut seen: FxHashMap<Vec<u32>, u32> = FxHashMap::default();
		let mut from: Vec<u32> = Vec::new();
		let mut index: Vec<u32> = Vec::with_capacity(t.len() * 3);
		for c in t.iter().flatten() {
			let k = *c as usize;
			let v = m.corner_verts[k];
			let mut key = Vec::with_capacity(4 + uvs.len() * 2);
			key.push(v);
			key.extend(normals[k].to_array().map(|x| (x * 16384.0).round() as i32 as u32));
			uvs.iter().for_each(|u| key.extend((u[k] + 0.0).to_array().map(f32::to_bits)));
			if let Some(a) = col.filter(|a| a.domain == r3d_core::Domain::Corner) {
				key.extend(a.data.get4(k).to_array().map(f32::to_bits));
			}
			index.push(*seen.entry(key).or_insert_with(|| {
				from.push(*c);
				from.len() as u32 - 1
			}));
		}
		let vert = |c: &u32| m.corner_verts[*c as usize] as usize;
		let mut a = json!({});
		a["POSITION"] = o.vec3s(&from.iter().map(|c| sp.to_file(m.positions[vert(c)])).collect::<Vec<_>>(), true).into();
		a["NORMAL"] = o.vec3s(&from.iter().map(|c| sp.back(normals[*c as usize])).collect::<Vec<_>>(), false).into();
		for (k, u) in uvs.iter().enumerate() {
			let f: Vec<f32> = from.iter().flat_map(|c| [u[*c as usize].x, 1.0 - u[*c as usize].y]).collect();
			a[format!("TEXCOORD_{k}")] = o.floats(&f, 2, "VEC2", Some(34962), false).into();
		}
		if let Some(x) = col {
			let f: Vec<f32> = from.iter().flat_map(|c| x.data.get4(if x.domain == r3d_core::Domain::Corner { *c as usize } else { vert(c) }).to_array()).collect();
			a["COLOR_0"] = o.floats(&f, 4, "VEC4", Some(34962), false).into();
		}
		if !s.joints.is_empty() {
			let (mut j, mut w) = (Vec::with_capacity(from.len() * 8), Vec::with_capacity(from.len() * 4));
			for c in &from {
				let v = vert(c);
				let mut l: Vec<(f32, u16)> = groups.iter().map(|(g, j)| (g[v], *j)).filter(|x| x.0 > 1e-5).collect();
				l.sort_by(|a, b| b.0.total_cmp(&a.0));
				// what is hardly stronger than the first one left out fades away: no step from one vertex to the next
				if let Some(t) = l.get(4).map(|x| x.0).filter(|t| l[0].0 > 1.02 * t) {
					l.iter_mut().for_each(|x| x.0 *= ((x.0 - t) / t).clamp(0.0, 1.0));
				}
				l.truncate(4);
				let sum: f32 = l.iter().map(|x| x.0).sum();
				if sum <= 0.0 {
					l = vec![(1.0, s.neutral)];
				}
				l.resize(4, (0.0, 0));
				for (x, k) in l {
					j.extend_from_slice(&k.to_le_bytes());
					w.push(if sum > 0.0 { x / sum } else { x });
				}
			}
			let v = o.view(&j, Some(34962));
			o.accessors.push(json!({ "bufferView": v, "componentType": 5123, "count": from.len(), "type": "VEC4" }));
			a["JOINTS_0"] = (o.accessors.len() - 1).into();
			a["WEIGHTS_0"] = o.floats(&w, 4, "VEC4", Some(34962), false).into();
		}
		let small = from.len() < 65535;
		let b: Vec<u8> = if small { index.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect() } else { index.iter().flat_map(|i| i.to_le_bytes()).collect() };
		let v = o.view(&b, Some(34963));
		o.accessors.push(json!({ "bufferView": v, "componentType": if small { 5123 } else { 5125 }, "count": index.len(), "type": "SCALAR" }));
		let mut p = json!({ "attributes": a, "indices": o.accessors.len() - 1, "mode": 4 });
		if let Some(Some(id)) = s.materials.get(slot).or(s.materials.first()) {
			p["material"] = o.surface(doc, *id, &names, col.is_some(), set)?.into();
		}
		if !keys.is_empty() {
			let l: Vec<Json> = keys.iter().map(|(_, _, d, n)| {
				let pos = o.vec3s(&from.iter().map(|c| sp.to_file(d[vert(c)])).collect::<Vec<_>>(), true);
				let nor = o.vec3s(&from.iter().map(|c| sp.back(n[*c as usize] - normals[*c as usize])).collect::<Vec<_>>(), false);
				json!({ "POSITION": pos, "NORMAL": nor })
			}).collect();
			p["targets"] = l.into();
		}
		o.report.triangles += t.len();
		prims.push(p);
	}
	if prims.is_empty() {
		return Ok(None);
	}
	let mut j = json!({ "name": name, "primitives": prims });
	if !keys.is_empty() {
		j["weights"] = json!(keys.iter().map(|k| k.1).collect::<Vec<_>>());
		j["extras"] = json!({ "targetNames": keys.iter().map(|k| k.0).collect::<Vec<_>>() });
	}
	o.meshes.push(j);
	Ok(Some(o.meshes.len() - 1))
}

fn trs(sp: &Space, m: Mat4) -> (Vec3, Quat, Vec3) {
	let (s, r, t) = decompose(m);
	(sp.to_file(t), sp.quat_back(Quat::from_mat3(&r)).normalize(), if sp.y_up { Vec3::new(s.x, s.z, s.y) } else { s })
}
fn put_trs(j: &mut Json, (t, q, s): (Vec3, Quat, Vec3)) {
	if t.length() > 1e-7 {
		j["translation"] = json!(t.to_array());
	}
	if q.w.abs() < 1.0 - 1e-7 {
		j["rotation"] = json!(q.to_array());
	}
	if s.distance(Vec3::ONE) > 1e-6 {
		j["scale"] = json!(s.to_array());
	}
}

/// The scene as nodes, meshes, skins and clips.
pub fn pack(doc: &Document, set: &Settings) -> Result<Package> {
	let scene = doc.active_scene();
	let sp = Space { y_up: !set.z_up, scale: 1.0 / ((scene.unit_scale as f32).max(1e-9) * set.scale.max(1e-9)) };
	let mut o = Out::default();
	// ---- what goes in
	let list: Vec<Id<Object>> = r3d_eval::visible_objects(doc, true).into_iter().map(|x| x.0).filter(|i| !set.take.selected || doc.objects.get(*i).is_some_and(|o| o.selected)).collect();
	ensure!(!list.is_empty(), "{}", if set.take.selected { "nothing is selected" } else { "the scene is empty" });
	let within: FxHashSet<Id<Object>> = list.iter().copied().collect();
	// shapes without their skeleton and shape keys: those travel on their own
	let mut bare = doc.clone();
	let mut skins: FxHashMap<Id<Object>, Id<Object>> = FxHashMap::default();
	for i in &list {
		let x = doc.objects.get(*i).unwrap();
		if x.data.is_none_or(|d| d.kind != DataKind::Mesh) && x.modifiers.is_empty() {
			continue;
		}
		let arm = x.modifiers.iter().find(|m| m.kind == "armature" && m.show_render).and_then(|m| m.params.get("object")?.as_ref()?.id::<Object>()).filter(|a| within.contains(a));
		let b = bare.objects.get_mut(*i).unwrap();
		if let Some(a) = arm {
			skins.insert(*i, a);
			b.modifiers.retain(|m| m.kind != "armature");
		}
		if !set.take.modifiers {
			b.modifiers.clear();
		}
	}
	let ids: Vec<Id<Mesh>> = bare.meshes.iter().filter(|m| m.1.shape_keys.len() > 1).map(|m| m.0).collect();
	for m in ids {
		let m = bare.meshes.get_mut(m).unwrap();
		m.shape_keys.clear();
	}
	let ev = Evaluator::new();
	let opt = Options { time: scene.frame, render: true, aspect: 1.0, camera: Id::NONE };
	let s = ev.scene(&bare, &opt);
	let now = ev.motion(doc, &[scene.frame], &opt).pop().context("no scene")?;

	// ---- nodes for objects, then for bones
	let turn = if sp.y_up { Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2) } else { Mat4::IDENTITY };
	let mut places: Vec<Place> = Vec::new();
	let mut at: FxHashMap<Id<Object>, usize> = FxHashMap::default();
	let mut bones: FxHashMap<(Id<Object>, String), usize> = FxHashMap::default();
	let mut order = list.clone();
	let depth = |i: &Id<Object>| std::iter::successors(doc.objects.get(*i).map(|o| o.parent), |p| doc.objects.get(*p).map(|o| o.parent)).take_while(|p| *p != Id::NONE).count();
	order.sort_by_key(depth);
	for i in &order {
		let x = doc.objects.get(*i).unwrap();
		let kind = x.data.map(|d| d.kind);
		if kind == Some(DataKind::Light) && !set.lights || kind == Some(DataKind::Camera) && !set.cameras {
			continue;
		}
		let mut parent = None;
		if !skins.contains_key(i) {
			let mut p = x.parent;
			if !x.parent_bone.is_empty() {
				parent = bones.get(&(p, x.parent_bone.clone())).copied();
			}
			while parent.is_none() && p != Id::NONE {
				parent = at.get(&p).copied();
				p = doc.objects.get(p).map_or(Id::NONE, |o| o.parent);
			}
		}
		let after = if matches!(kind, Some(DataKind::Light | DataKind::Camera)) { turn } else { Mat4::IDENTITY };
		at.insert(*i, places.len());
		places.push(Place { object: *i, bone: None, parent, after, node: places.len() });
		// ---- bones
		if let Some(arm) = x.data_id::<r3d_core::Armature>().and_then(|a| doc.armatures.get(a)) {
			let mut left: Vec<&r3d_core::Bone> = arm.bones.iter().collect();
			while !left.is_empty() {
				let n = left.len();
				left.retain(|b| {
					let up = if b.parent.is_empty() || arm.bones.iter().all(|x| x.name != b.parent) { Some(at[i]) } else { bones.get(&(*i, b.parent.clone())).copied() };
					let Some(up) = up else { return true };
					bones.insert((*i, b.name.clone()), places.len());
					places.push(Place { object: *i, bone: Some(b.name.clone()), parent: Some(up), after: Mat4::IDENTITY, node: places.len() });
					false
				});
				if left.len() == n {
					bail!("the bones of '{}' are parented in a circle", x.name);
				}
			}
		}
	}
	let rest = |p: &Place| -> Option<Mat4> {
		let a = doc.objects.get(p.object)?.data_id::<r3d_core::Armature>()?;
		doc.armatures.get(a)?.bones.iter().find(|b| Some(&b.name) == p.bone.as_ref()).map(|b| b.rest())
	};
	// place in the world at a moment, in the axes of the node
	let world = |m: &Moment, p: &Place| -> Mat4 {
		let w = m.world.matrix(p.object);
		match &p.bone {
			Some(b) => w * m.world.poses.get(&p.object).and_then(|x| x.get(b)).copied().or_else(|| rest(p)).unwrap_or_default(),
			None => w * p.after,
		}
	};
	let local = |m: &Moment, k: usize| -> (Vec3, Quat, Vec3) {
		let p = &places[k];
		if p.bone.is_none() && skins.contains_key(&p.object) {
			return (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE);
		}
		let up = p.parent.map_or(Mat4::IDENTITY, |u| world(m, &places[u]));
		trs(&sp, up.inverse() * world(m, p))
	};
	let mut base: Vec<(Vec3, Quat, Vec3)> = Vec::new();
	for (k, p) in places.iter().enumerate() {
		let x = doc.objects.get(p.object).unwrap();
		// bones stand at rest in the node tree; the pose is in the animation
		let l = match (&p.bone, set.animation) {
			(Some(_), true) => {
				let up = &places[p.parent.unwrap()];
				trs(&sp, if up.bone.is_some() { rest(up).unwrap_or_default().inverse() } else { Mat4::IDENTITY } * rest(p).unwrap_or_default())
			}
			_ => local(&now, k),
		};
		let mut j = json!({ "name": p.bone.as_ref().unwrap_or(&x.name) });
		put_trs(&mut j, l);
		base.push(l);
		let extra: serde_json::Map<String, Json> = if p.bone.is_some() { Default::default() } else { x.props.iter().filter(|p| !matches!(p.1, Value::None | Value::Ref(_))).map(|(k, v)| (k.clone(), doc.to_json(v))).collect() };
		if !extra.is_empty() {
			j["extras"] = Json::Object(extra);
		}
		o.nodes.push(j);
	}

	// ---- shapes
	let mut shared: FxHashMap<(u64, Vec<Option<Id<Material>>>, Id<Object>), Option<usize>> = FxHashMap::default();
	for i in s.instances.iter().filter(|i| i.volume.is_none()) {
		let Some(&root) = at.get(&i.root) else { continue };
		let own = i.object == i.root && i.copy == 0;
		let x = doc.objects.get(i.object).unwrap();
		let arm = skins.get(&i.object).copied().filter(|_| own);
		let source = x.data_id::<Mesh>().and_then(|m| doc.meshes.get(m));
		let key = (i.mesh.key, i.materials.clone(), arm.unwrap_or(Id::NONE));
		let mut skin = None;
		let mesh = match shared.get(&key) {
			Some(m) if arm.is_none() => *m,
			_ => {
				let mut joints: Vec<(String, u16)> = Vec::new();
				let mut neutral = 0;
				if let Some(a) = arm {
					let data = doc.objects.get(a).and_then(|a| a.data_id()).and_then(|a| doc.armatures.get(a)).context("the armature of a mesh has no bones")?;
					let into = now.world.matrix(a).inverse() * now.world.matrix(i.object);
					let (mut nodes, mut bind) = (Vec::new(), Vec::new());
					let mut add = |n: usize, m: Mat4| {
						nodes.push(n);
						let c = sp.basis();
						bind.extend((c.inverse() * m * c).to_cols_array());
					};
					for b in data.bones.iter().filter(|b| b.deform) {
						joints.push((b.name.clone(), nodes_len(&joints)));
						add(bones[&(a, b.name.clone())], b.rest().inverse() * into);
					}
					ensure!(!joints.is_empty(), "the armature of '{}' has no deforming bones", x.name);
					let m = &i.mesh.src;
					let groups: Vec<_> = joints.iter().filter_map(|j| m.group(&j.0)).collect();
					if (0..m.verts()).any(|v| groups.iter().all(|g| g[v] <= 1e-5)) {
						// vertices nothing holds stay with the armature
						neutral = joints.len() as u16;
						let n = o.nodes.len();
						o.nodes.push(json!({ "name": "neutral_bone" }));
						child(&mut o.nodes, at[&a], n);
						add(n, into);
					}
					let b = o.floats(&bind, 16, "MAT4", None, false);
					o.skins.push(json!({ "name": doc.objects.get(a).unwrap().name, "joints": nodes, "inverseBindMatrices": b, "skeleton": at[&a] }));
					skin = Some(o.skins.len() - 1);
				}
				let whole = i.mesh.whole();
				let colors = whole.attrs.contains_key(attr::COLOR) || !whole.active_color.is_empty();
				let name = x.data.and_then(|d| doc.name_of(d)).unwrap_or(&x.name).to_string();
				let m = write_mesh(&mut o, doc, &sp, &name, &Shape { mesh: &whole, keys: source, materials: i.materials.clone(), joints, neutral, colors }, set)?;
				if arm.is_none() {
					shared.insert(key, m);
				}
				m
			}
		};
		let Some(mesh) = mesh else { continue };
		let n = if own && o.nodes[root].get("mesh").is_none() { root } else {
			let mut j = json!({ "name": format!("{} {}", x.name, i.copy) });
			put_trs(&mut j, trs(&sp, world(&now, &places[root]).inverse() * i.matrix));
			o.nodes.push(j);
			let n = o.nodes.len() - 1;
			child(&mut o.nodes, root, n);
			n
		};
		o.nodes[n]["mesh"] = mesh.into();
		if let Some(s) = skin {
			o.nodes[n]["skin"] = s.into();
		}
	}
	// ---- lights and cameras
	for (k, p) in places.iter().enumerate().filter(|p| p.1.bone.is_none()) {
		let x = doc.objects.get(p.object).unwrap();
		if let Some(l) = x.data_id::<Light>().and_then(|l| doc.lights.get(l)) {
			let area = sp.scale * sp.scale;
			let w = l.power * l.exposure.exp2();
			let mut j = json!({ "name": l.name, "color": l.color.to_array() });
			let cd = w * crate::gltf_in::LUMENS_PER_WATT / (4.0 * std::f32::consts::PI) / area;
			match l.kind {
				LightKind::Point => (j["type"], j["intensity"]) = ("point".into(), cd.into()),
				LightKind::Sun => (j["type"], j["intensity"]) = ("directional".into(), (w * crate::gltf_in::LUMENS_PER_WATT).into()),
				LightKind::Spot => {
					(j["type"], j["intensity"]) = ("spot".into(), cd.into());
					let outer = (l.spot_size * 0.5).clamp(1e-3, std::f32::consts::FRAC_PI_2);
					j["spot"] = json!({ "outerConeAngle": outer, "innerConeAngle": (outer * (1.0 - l.spot_blend)).min(outer - 1e-4).max(0.0) });
				}
				_ => {
					if !set.plain {
						o.note(format!("light '{}': the format has no area lights, so it is left out", l.name));
					}
					continue;
				}
			}
			o.used.insert("KHR_lights_punctual");
			o.lights.push(j);
			o.nodes[k]["extensions"] = json!({ "KHR_lights_punctual": { "light": o.lights.len() - 1 } });
		}
		if let Some(c) = x.data_id::<Camera>().and_then(|c| doc.cameras.get(c)) {
			let a = scene.render.width as f32 / scene.render.height.max(1) as f32;
			let (near, far) = (c.clip_start / sp.scale, c.clip_end / sp.scale);
			let j = if c.kind == CameraKind::Orthographic {
				let s = c.ortho_scale * 0.5 / sp.scale;
				json!({ "type": "orthographic", "name": c.name, "orthographic": { "xmag": s, "ymag": s / a, "znear": near, "zfar": far } })
			} else {
				let l = r3d_eval::lens(&now.doc, &now.world, p.object, a);
				let t = l.map_or(c.sensor_width * 0.5 / c.lens, |l| l.tan);
				json!({ "type": "perspective", "name": c.name, "perspective": { "aspectRatio": a, "yfov": 2.0 * (t / a.max(1.0)).atan(), "znear": near, "zfar": far } })
			};
			o.cameras.push(j);
			o.nodes[k]["camera"] = (o.cameras.len() - 1).into();
		}
	}
	for (k, p) in places.iter().enumerate() {
		if let Some(u) = p.parent {
			child(&mut o.nodes, u, k);
		}
	}
	if set.animation {
		clips(doc, &mut o, &places, &base, set, &|m, k| local(m, k))?;
	}

	// ---- the file
	let mut kid = vec![false; o.nodes.len()];
	o.nodes.iter().flat_map(|n| n["children"].as_array().into_iter().flatten()).filter_map(|c| c.as_u64()).for_each(|c| kid[c as usize] = true);
	let roots: Vec<usize> = (0..o.nodes.len()).filter(|i| !kid[*i]).collect();
	let mut j = json!({ "asset": { "version": "2.0", "generator": format!("{} {}", r3d_core::APP_NAME, r3d_core::VERSION) }, "scene": 0, "scenes": [{ "name": scene.name, "nodes": roots }] });
	o.report.nodes = o.nodes.len();
	o.report.animations = o.animations.len();
	for (k, v) in [("nodes", o.nodes), ("meshes", o.meshes), ("materials", o.materials), ("textures", o.textures), ("images", o.images), ("samplers", o.samplers), ("cameras", o.cameras), ("skins", o.skins), ("animations", o.animations), ("accessors", o.accessors), ("bufferViews", o.views)] {
		if !v.is_empty() {
			j[k] = v.into();
		}
	}
	if !o.lights.is_empty() {
		j["extensions"] = json!({ "KHR_lights_punctual": { "lights": o.lights } });
	}
	if !o.used.is_empty() {
		j["extensionsUsed"] = json!(o.used);
	}
	o.bin.resize(o.bin.len().next_multiple_of(4), 0);
	let mut objects = vec![None; o.report.nodes];
	places.iter().filter(|p| p.bone.is_none()).for_each(|p| objects[p.node] = Some(p.object));
	Ok(Package { json: j, bin: o.bin, report: o.report, bodies: o.bodies, objects, space: sp })
}
pub fn write(doc: &Document, path: &Path, set: &Settings) -> Result<Report> {
	let Package { json: mut j, bin, report, .. } = pack(doc, set)?;
	if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gltf")) {
		if !bin.is_empty() {
			let b = path.with_extension("bin");
			j["buffers"] = json!([{ "byteLength": bin.len(), "uri": b.file_name().unwrap_or_default().to_string_lossy() }]);
			crate::common::write(&b, &bin)?;
		}
		crate::common::write(path, &serde_json::to_vec_pretty(&j)?)?;
	} else {
		if !bin.is_empty() {
			j["buffers"] = json!([{ "byteLength": bin.len() }]);
		}
		let mut t = serde_json::to_vec(&j)?;
		t.resize(t.len().next_multiple_of(4), b' ');
		let mut f = Vec::with_capacity(t.len() + bin.len() + 28);
		f.extend_from_slice(b"glTF");
		let all = 12 + 8 + t.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
		for v in [2u32, u32::try_from(all).context("the file would be larger than 4 GB; write .gltf")?, t.len() as u32] {
			f.extend_from_slice(&v.to_le_bytes());
		}
		f.extend_from_slice(b"JSON");
		f.extend_from_slice(&t);
		if !bin.is_empty() {
			f.extend_from_slice(&(bin.len() as u32).to_le_bytes());
			f.extend_from_slice(b"BIN\0");
			f.extend_from_slice(&bin);
		}
		crate::common::write(path, &f)?;
	}
	Ok(report)
}
fn nodes_len(j: &[(String, u16)]) -> u16 {
	j.len() as u16
}
fn child(nodes: &mut [Json], of: usize, c: usize) {
	match nodes[of]["children"].as_array_mut() {
		Some(l) => l.push(c.into()),
		None => nodes[of]["children"] = json!([c]),
	}
}

// ---- movement
/// Every set of actions becomes a clip of its own: the scene as it plays, then each muted NLA track.
fn clips(doc: &Document, o: &mut Out, places: &[Place], base: &[(Vec3, Quat, Vec3)], set: &Settings, local: &dyn Fn(&Moment, usize) -> (Vec3, Quat, Vec3)) -> Result<()> {
	let sc = doc.active_scene();
	let owners: Vec<DataRef> = doc.animated();
	let anim = |r: &DataRef| doc.anim(*r).cloned().unwrap_or_default();
	let mut list: Vec<(String, Document, f64, f64)> = Vec::new();
	let playing = |a: &AnimData| a.action != Id::NONE || !a.drivers.is_empty() || a.nla.iter().any(|t| !t.mute && !t.strips.is_empty());
	let on: Vec<&DataRef> = owners.iter().filter(|r| playing(&anim(r))).collect();
	if !on.is_empty() {
		let names: FxHashSet<String> = on.iter().filter_map(|r| doc.actions.get(anim(r).action)).map(|a| a.name.clone()).collect();
		// "Walk_Body" and "Walk_Arm" came from one clip called Walk
		let common = names.iter().next().map(|f| f.split('_').next().unwrap_or(f).to_string()).filter(|c| names.len() > 1 && names.iter().all(|n| n.starts_with(&format!("{c}_"))));
		let name = if names.len() == 1 { names.into_iter().next().unwrap() } else { common.unwrap_or_else(|| sc.name.clone()) };
		list.push((name, doc.clone(), sc.frame_start as f64, sc.frame_end as f64));
	}
	let mut later: Vec<String> = Vec::new();
	for t in owners.iter().flat_map(|r| anim(r).nla).filter(|t| t.mute && !t.strips.is_empty()) {
		if !later.contains(&t.name) {
			later.push(t.name.clone());
		}
	}
	for n in later {
		let mut d = doc.clone();
		let (mut a, mut b) = (f64::MAX, f64::MIN);
		for r in &owners {
			let Some(x) = d.anim_mut(*r) else { continue };
			let strip = x.nla.iter().find(|t| t.mute && t.name == n).and_then(|t| t.strips.first()).cloned();
			x.nla.clear();
			x.action = strip.as_ref().map_or(Id::NONE, |s| s.action);
			if let Some(s) = strip {
				(a, b) = (a.min(s.action_start), b.max(s.action_end));
			}
		}
		if a < b {
			list.push((n, d, a, b));
		}
	}
	let fps = sc.fps.max(0.01);
	for (name, d, a, b) in list {
		let n = (b - a).round().max(0.0) as usize + 1;
		let times: Vec<f64> = (0..n).map(|i| a + i as f64).collect();
		let ev = Evaluator::new();
		let m = ev.motion(&d, &times, &Options { time: a, render: true, aspect: 1.0, camera: Id::NONE });
		let (mut samplers, mut channels) = (Vec::new(), Vec::new());
		let mut clocks: FxHashMap<Vec<u32>, usize> = FxHashMap::default();
		let mut put = |o: &mut Out, node: usize, path: &str, keep: Vec<usize>, v: Vec<f32>, comps: usize, ty: &str| {
			let t: Vec<f32> = keep.iter().map(|i| *i as f32 / fps as f32).collect();
			let clock = *clocks.entry(t.iter().map(|t| t.to_bits()).collect()).or_insert_with(|| o.floats(&t, 1, "SCALAR", None, true));
			let out = o.floats(&v, comps, ty, None, false);
			samplers.push(json!({ "input": clock, "output": out, "interpolation": "LINEAR" }));
			channels.push(json!({ "sampler": samplers.len() - 1, "target": { "node": node, "path": path } }));
		};
		for (k, p) in places.iter().enumerate() {
			let l: Vec<(Vec3, Quat, Vec3)> = m.iter().map(|m| local(m, k)).collect();
			let still = base[k];
			let e = set.tolerance.max(0.0);
			let size = l.iter().fold(still.0.length(), |a, x| a.max(x.0.length())).max(1e-3);
			if l.iter().any(|x| x.0.distance(still.0) > e * size) {
				let keep = thin(l.len(), |i, a, b, t| l[i].0.distance(l[a].0.lerp(l[b].0, t)) <= e * size);
				put(o, p.node, "translation", keep.clone(), keep.iter().flat_map(|i| l[*i].0.to_array()).collect(), 3, "VEC3");
			}
			let turned = |a: Quat, b: Quat| 2.0 * (1.0 - a.dot(b).abs()).max(0.0).sqrt();
			if l.iter().any(|x| turned(x.1, still.1) > e.max(3e-4)) {
				let mut q: Vec<Quat> = l.iter().map(|x| x.1).collect();
				for i in 1..q.len() {
					if q[i].dot(q[i - 1]) < 0.0 {
						q[i] = -q[i];
					}
				}
				let keep = thin(q.len(), |i, a, b, t| q[a].dot(q[b]) > 0.2 && turned(q[i], q[a].slerp(q[b], t)) <= e.max(3e-4));
				put(o, p.node, "rotation", keep.clone(), keep.iter().flat_map(|i| q[*i].to_array()).collect(), 4, "VEC4");
			}
			if l.iter().any(|x| x.2.distance(still.2) > e * still.2.length().max(1e-3)) {
				let keep = thin(l.len(), |i, a, b, t| l[i].2.distance(l[a].2.lerp(l[b].2, t)) <= e * still.2.length().max(1e-3));
				put(o, p.node, "scale", keep.clone(), keep.iter().flat_map(|i| l[*i].2.to_array()).collect(), 3, "VEC3");
			}
			// ---- shape keys
			if p.bone.is_some() || o.nodes[k].get("mesh").is_none() {
				continue;
			}
			let mesh = o.nodes[k]["mesh"].as_u64().unwrap() as usize;
			let Some(first) = o.meshes[mesh]["weights"].as_array().cloned() else { continue };
			let Some(id) = doc.objects.get(p.object).and_then(|x| x.data_id::<Mesh>()) else { continue };
			let w: Vec<Vec<f32>> = m.iter().map(|m| m.doc.meshes.get(id).map_or(vec![], |m| m.shape_keys[1..].iter().filter(|x| !x.mute).map(|x| x.value).collect())).collect();
			let c = first.len();
			if c > 0 && w.iter().all(|w| w.len() == c) && w.iter().any(|w| w.iter().zip(&first).any(|(a, b)| (a - b.as_f64().unwrap_or(0.0) as f32).abs() > 1e-4)) {
				let keep = thin(w.len(), |i, a, b, t| (0..c).all(|k| (w[i][k] - (w[a][k] + (w[b][k] - w[a][k]) * t)).abs() <= e.max(1e-4)));
				put(o, p.node, "weights", keep.clone(), keep.iter().flat_map(|i| w[*i].clone()).collect(), 1, "SCALAR");
			}
		}
		if !channels.is_empty() {
			o.animations.push(json!({ "name": name, "samplers": samplers, "channels": channels }));
		}
	}
	Ok(())
}
/// Which of `n` samples have to stay so that straight lines between them pass the test.
pub fn thin(n: usize, fits: impl Fn(usize, usize, usize, f32) -> bool) -> Vec<usize> {
	if n < 2 {
		return (0..n).collect();
	}
	let mut keep = vec![0];
	let mut a = 0;
	while a + 1 < n {
		// the longest step that still fits, found by doubling and then halving
		let ok = |b: usize| (a + 1..b).all(|i| fits(i, a, b, (i - a) as f32 / (b - a) as f32));
		let (mut good, mut step) = (a + 1, 2);
		while a + step < n && ok(a + step) {
			good = a + step;
			step *= 2;
		}
		let mut bad = (a + step).min(n);
		while bad - good > 1 {
			let mid = (good + bad) / 2;
			if ok(mid) { good = mid } else { bad = mid }
		}
		keep.push(good);
		a = good;
	}
	keep
}
#[cfg(test)]
mod tests {
	#[test]
	fn straight_lines_need_two_keys() {
		let v: Vec<f32> = (0..50).map(|i| if i < 20 { i as f32 } else { 20.0 }).collect();
		let k = super::thin(50, |i, a, b, t| (v[i] - (v[a] + (v[b] - v[a]) * t)).abs() < 1e-3);
		assert_eq!(k, [0, 20, 49]);
		assert_eq!(super::thin(1, |_, _, _, _| true), [0]);
	}
}
