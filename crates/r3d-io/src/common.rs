//! What every format needs: axes and units, simple materials, pictures, evaluated meshes.
use anyhow::{Context, Result, bail};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::{AttrData, ColorSpace, Document, Domain, Id, Image, ImageSource, Material, Mesh, Node, NodeTree, Object, Pixels, TreeKind, Value, attr};
use r3d_eval::{Evaluator, Options};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// From the axes and units of a file to ours (Z up, scene units).
#[derive(Clone, Copy, Debug)]
pub struct Space {
	pub y_up: bool,
	pub scale: f32,
}
impl Space {
	pub fn to_ours(&self, p: Vec3) -> Vec3 {
		self.turn(p) * self.scale
	}
	pub fn to_file(&self, p: Vec3) -> Vec3 {
		self.back(p) / self.scale
	}
	/// A direction, without the scale.
	pub fn turn(&self, p: Vec3) -> Vec3 {
		if self.y_up { Vec3::new(p.x, -p.z, p.y) } else { p }
	}
	pub fn back(&self, p: Vec3) -> Vec3 {
		if self.y_up { Vec3::new(p.x, p.z, -p.y) } else { p }
	}
	pub fn quat(&self, q: Quat) -> Quat {
		if self.y_up { Quat::from_xyzw(q.x, -q.z, q.y, q.w) } else { q }
	}
	pub fn quat_back(&self, q: Quat) -> Quat {
		if self.y_up { Quat::from_xyzw(q.x, q.z, -q.y, q.w) } else { q }
	}
	/// The axes and the unit of the file, seen from ours.
	pub fn basis(&self) -> Mat4 {
		Mat4::from_cols(self.turn(Vec3::X * self.scale).extend(0.0), self.turn(Vec3::Y * self.scale).extend(0.0), self.turn(Vec3::Z * self.scale).extend(0.0), Vec4::W)
	}
	pub fn size(&self, s: Vec3) -> Vec3 {
		if self.y_up { Vec3::new(s.x, s.z, s.y) } else { s }
	}
}

/// What most formats know about a surface.
#[derive(Clone, Debug)]
pub struct Look {
	pub name: String,
	pub base: Vec4,
	pub metallic: f32,
	pub roughness: f32,
	pub emission: Vec3,
	pub emission_strength: f32,
	pub ior: f32,
	pub transmission: f32,
	pub coat: f32,
	pub coat_roughness: f32,
	pub sheen: Vec3,
	pub sheen_roughness: f32,
	pub specular: f32,
	pub anisotropy: f32,
	pub unlit: bool,
	pub blend: bool,
	pub clip: Option<f32>,
	pub double_sided: bool,
	pub normal_strength: f32,
	pub vertex_color: bool,
	/// input of the surface, picture, channel ("" = colour, "r", "g", "b", "a"), place on the surface
	pub maps: Vec<Map>,
}
#[derive(Clone, Debug)]
pub struct Map {
	pub input: &'static str,
	pub image: Id<Image>,
	pub channel: &'static str,
	pub factor: Vec4,
	pub offset: Vec2,
	pub scale: Vec2,
	pub rotation: f32,
	pub uv: String,
	pub closest: bool,
	pub extension: &'static str,
}
impl Map {
	pub fn new(input: &'static str, image: Id<Image>, channel: &'static str) -> Map {
		Map { input, image, channel, factor: Vec4::ONE, offset: Vec2::ZERO, scale: Vec2::ONE, rotation: 0.0, uv: String::new(), closest: false, extension: "repeat" }
	}
}
impl Default for Look {
	fn default() -> Self {
		Look {
			name: "Material".into(),
			base: Vec4::new(0.8, 0.8, 0.8, 1.0),
			metallic: 0.0,
			roughness: 0.5,
			emission: Vec3::ZERO,
			emission_strength: 1.0,
			ior: 1.5,
			transmission: 0.0,
			coat: 0.0,
			coat_roughness: 0.03,
			sheen: Vec3::ZERO,
			sheen_roughness: 0.5,
			specular: 0.5,
			anisotropy: 0.0,
			unlit: false,
			blend: false,
			clip: None,
			double_sided: true,
			normal_strength: 1.0,
			vertex_color: false,
			maps: Vec::new(),
		}
	}
}

fn node(t: &mut NodeTree, kind: &str, name: &str, x: f32, y: f32, params: &[(&str, Value)], inputs: &[(&str, Value)]) -> u32 {
	let m = |l: &[(&str, Value)]| l.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
	t.add(Node { kind: kind.into(), name: name.into(), location: Vec2::new(x, y), params: m(params), inputs: m(inputs), ..Default::default() })
}
/// A node material with everything a `Look` says.
pub fn material(l: &Look) -> Material {
	let mut m = Material { name: l.name.clone(), viewport_color: l.base, viewport_metallic: l.metallic, viewport_roughness: l.roughness, backface_culling: !l.double_sided, ..Default::default() };
	m.alpha_mode = if l.clip.is_some() { r3d_core::AlphaMode::Clip } else if l.blend { r3d_core::AlphaMode::Blend } else { r3d_core::AlphaMode::Opaque };
	m.alpha_clip = l.clip.unwrap_or(0.5);
	let mut t = NodeTree::new(TreeKind::Shader);
	let out = node(&mut t, "output_material", "Material Output", 320.0, 0.0, &[], &[]);
	let col = |v: Vec3| Value::Vec3(v);
	if l.unlit {
		let e = node(&mut t, "emission", "Emission", 0.0, 0.0, &[], &[("Color", col(l.base.truncate()))]);
		t.link(e, "Emission", out, "Surface", false);
		if let Some(p) = l.maps.iter().find(|p| p.input == "Base Color") {
			let i = picture(&mut t, p, 0.0);
			t.link(i, "Color", e, "Color", false);
		}
		m.nodes = t;
		return m;
	}
	let f = |v: f32| Value::Float(v as f64);
	let glow = if l.emission.max_element() > 0.0 || l.maps.iter().any(|p| p.input == "Emission Color") { l.emission_strength } else { 0.0 };
	let sheen = l.sheen.max_element();
	let p = node(&mut t, "bsdf_principled", "Principled BSDF", 0.0, 0.0, &[], &[
		("Base Color", col(l.base.truncate())),
		("Metallic", f(l.metallic)),
		("Roughness", f(l.roughness)),
		("IOR", f(l.ior)),
		("Alpha", f(l.base.w)),
		("Transmission Weight", f(l.transmission)),
		("Coat Weight", f(l.coat)),
		("Coat Roughness", f(l.coat_roughness)),
		("Specular IOR Level", f(l.specular)),
		("Anisotropic", f(l.anisotropy)),
		("Sheen Weight", f(sheen)),
		("Sheen Roughness", f(l.sheen_roughness)),
		("Sheen Tint", col(if sheen > 0.0 { l.sheen / sheen } else { Vec3::ONE })),
		("Emission Color", col(if l.emission.max_element() > 0.0 { l.emission } else { Vec3::ONE })),
		("Emission Strength", f(glow)),
	]);
	t.link(p, "BSDF", out, "Surface", false);
	// ---- pictures: one node per picture and place, however many inputs read it
	let mut made: Vec<(&Map, u32)> = Vec::new();
	let mut split: FxHashMap<u32, u32> = FxHashMap::default();
	let mut y = 260.0;
	for q in &l.maps {
		let same = |a: &Map| a.image == q.image && a.uv == q.uv && a.offset == q.offset && a.scale == q.scale && a.rotation == q.rotation;
		let i = match made.iter().find(|(a, _)| same(a)) {
			Some((_, i)) => *i,
			None => {
				let i = picture(&mut t, q, y);
				y -= 300.0;
				made.push((q, i));
				i
			}
		};
		let (mut from, mut socket) = (i, if q.channel == "a" { "Alpha" } else { "Color" });
		if let Some(k) = ["r", "g", "b"].iter().position(|c| *c == q.channel) {
			from = *split.entry(i).or_insert_with(|| {
				let s = node(&mut t, "separate_color", "Separate Color", -260.0, y + 260.0, &[], &[]);
				t.link(i, "Color", s, "Color", false);
				s
			});
			socket = ["Red", "Green", "Blue"][k];
		}
		if q.input == "Normal" || q.input == "Coat Normal" {
			let n = node(&mut t, "normal_map", "Normal Map", -260.0, y + 260.0, &[], &[("Strength", f(l.normal_strength))]);
			t.link(from, socket, n, "Color", false);
			t.link(n, "Normal", p, q.input, false);
			continue;
		}
		if q.input == "Bump" {
			let n = node(&mut t, "bump", "Bump", -260.0, y + 260.0, &[], &[("Strength", f(l.normal_strength.min(1.0)))]);
			t.link(from, socket, n, "Height", false);
			t.link(n, "Normal", p, "Normal", false);
			continue;
		}
		// a factor beside the picture multiplies it
		if q.factor != Vec4::ONE {
			let color = q.channel.is_empty();
			let mul = if color {
				node(&mut t, "mix", "Tint", -220.0, y + 260.0, &[("blend", "multiply".into())], &[("Fac", f(1.0)), ("B", col(q.factor.truncate()))])
			} else {
				node(&mut t, "math", "Scale", -220.0, y + 260.0, &[("operation", "multiply".into())], &[("B", f(q.factor.x))])
			};
			t.link(from, socket, mul, "A", false);
			(from, socket) = (mul, if color { "Result" } else { "Value" });
		}
		t.link(from, socket, p, q.input, false);
	}
	if l.vertex_color && !l.maps.iter().any(|m| m.input == "Base Color") {
		let v = node(&mut t, "attribute", "Color Attribute", -260.0, 260.0, &[("name", attr::COLOR.into())], &[]);
		t.link(v, "Color", p, "Base Color", false);
	}
	m.nodes = t;
	m
}
fn picture(t: &mut NodeTree, p: &Map, y: f32) -> u32 {
	let i = node(t, "tex_image", "Image Texture", -520.0, y, &[("image", Value::Ref(p.image.into())), ("interpolation", if p.closest { "closest" } else { "linear" }.into()), ("extension", p.extension.into())], &[]);
	let moved = p.offset != Vec2::ZERO || p.scale != Vec2::ONE || p.rotation != 0.0;
	if moved || !p.uv.is_empty() {
		let u = node(t, "uv_map", "UV Map", -920.0, y, &[("name", p.uv.clone().into())], &[]);
		if moved {
			let m = node(t, "mapping", "Mapping", -720.0, y, &[], &[("Location", Value::Vec3(p.offset.extend(0.0))), ("Rotation", Value::Vec3(Vec3::new(0.0, 0.0, p.rotation))), ("Scale", Value::Vec3(p.scale.extend(1.0)))]);
			t.link(u, "UV", m, "Vector", false);
			t.link(m, "Vector", i, "Vector", false);
		} else {
			t.link(u, "UV", i, "Vector", false);
		}
	}
	i
}

/// What an exporter can say about a material: read back from its Principled node, or the viewport look of anything else.
pub fn look_of(doc: &Document, id: Id<Material>) -> Look {
	let Some(m) = doc.materials.get(id) else { return Look::default() };
	let mut l = Look { name: m.name.clone(), base: m.viewport_color, metallic: m.viewport_metallic, roughness: m.viewport_roughness, double_sided: !m.backface_culling, ..Default::default() };
	l.clip = (m.alpha_mode == r3d_core::AlphaMode::Clip).then_some(m.alpha_clip);
	let t = &m.nodes;
	let shader = t.by_kind("output_material").and_then(|o| t.input_link(o.id, "Surface")).and_then(|l| t.node(l.from));
	let Some(n) = shader else { return l };
	let num = |k: &str, or: f32| n.inputs.get(k).and_then(|v| v.as_f64()).map_or(or, |v| v as f32);
	let col = |k: &str, or: Vec3| match n.inputs.get(k) {
		Some(Value::Vec3(v)) => *v,
		Some(Value::Vec4(v)) => v.truncate(),
		_ => or,
	};
	match n.kind.as_str() {
		"emission" => {
			l.unlit = true;
			l.base = col("Color", Vec3::ONE).extend(1.0);
			l.maps.extend(follow(doc, t, n.id, "Color", "Base Color"));
			return l;
		}
		"bsdf_principled" => {}
		_ => return l,
	}
	l.base = col("Base Color", Vec3::splat(0.8)).extend(num("Alpha", 1.0));
	l.metallic = num("Metallic", 0.0);
	l.roughness = num("Roughness", 0.5);
	l.ior = num("IOR", 1.45);
	l.transmission = num("Transmission Weight", 0.0);
	l.coat = num("Coat Weight", 0.0);
	l.coat_roughness = num("Coat Roughness", 0.03);
	l.specular = num("Specular IOR Level", 0.5);
	l.anisotropy = num("Anisotropic", 0.0);
	l.sheen = col("Sheen Tint", Vec3::ONE) * num("Sheen Weight", 0.0);
	l.sheen_roughness = num("Sheen Roughness", 0.5);
	l.emission_strength = num("Emission Strength", 0.0);
	l.emission = if l.emission_strength > 0.0 { col("Emission Color", Vec3::ONE) } else { Vec3::ZERO };
	for i in ["Base Color", "Metallic", "Roughness", "Alpha", "Normal", "Emission Color", "Transmission Weight", "Coat Weight", "Coat Roughness"] {
		if let Some(p) = follow(doc, t, n.id, i, i) {
			l.maps.push(p);
		}
	}
	if let Some(k) = t.input_link(n.id, "Normal").and_then(|k| t.node(k.from)).filter(|k| k.kind == "normal_map") {
		l.normal_strength = k.inputs.get("Strength").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
	}
	l.blend = l.clip.is_none() && (l.base.w < 1.0 || l.maps.iter().any(|m| m.input == "Alpha"));
	l
}
/// The picture an input finally reads, through the nodes that formats can express.
fn follow(doc: &Document, t: &NodeTree, id: u32, socket: &str, input: &'static str) -> Option<Map> {
	let mut l = t.input_link(id, socket)?;
	let mut channel = "";
	let mut factor = Vec4::ONE;
	for _ in 0..8 {
		let n = t.node(l.from)?;
		match n.kind.as_str() {
			"tex_image" => {
				let image = n.params.get("image")?.as_ref()?.id::<Image>()?;
				doc.images.get(image)?;
				let mut m = Map::new(input, image, if l.from_socket == "Alpha" { "a" } else { channel });
				m.factor = factor;
				m.closest = n.params.get("interpolation").and_then(|v| v.as_str()) == Some("closest");
				m.extension = match n.params.get("extension").and_then(|v| v.as_str()) {
					Some("extend" | "clip") => "extend",
					Some("mirror") => "mirror",
					_ => "repeat",
				};
				if let Some(v) = t.input_link(n.id, "Vector").and_then(|l| t.node(l.from)) {
					let mut u = v;
					if v.kind == "mapping" {
						let g = |k: &str, or: Vec3| if let Some(Value::Vec3(x)) = v.inputs.get(k) { *x } else { or };
						(m.offset, m.rotation, m.scale) = (g("Location", Vec3::ZERO).truncate(), g("Rotation", Vec3::ZERO).z, g("Scale", Vec3::ONE).truncate());
						u = t.input_link(v.id, "Vector").and_then(|l| t.node(l.from)).unwrap_or(v);
					}
					if u.kind == "uv_map" {
						m.uv = u.params.get("name").and_then(|v| v.as_str()).unwrap_or("").into();
					}
				}
				return Some(m);
			}
			"separate_color" => {
				channel = match l.from_socket.as_str() { "Red" => "r", "Green" => "g", _ => "b" };
				l = t.input_link(n.id, "Color")?;
			}
			"normal_map" => l = t.input_link(n.id, "Color")?,
			"mix" if n.params.get("blend").and_then(|v| v.as_str()) == Some("multiply") => {
				if let Some(Value::Vec3(v)) = n.inputs.get("B") {
					factor *= v.extend(1.0);
				}
				l = t.input_link(n.id, "A")?;
			}
			"math" if n.params.get("operation").and_then(|v| v.as_str()) == Some("multiply") => {
				factor *= n.inputs.get("B").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
				l = t.input_link(n.id, "A")?;
			}
			_ => return None,
		}
	}
	None
}

/// A picture file as a datablock with its pixels inside.
pub fn image(doc: &mut Document, name: &str, bytes: &[u8], path: &str, space: ColorSpace) -> Result<Id<Image>> {
	let read = || r3d_nodes::commands::pixels_from(bytes, space).with_context(|| format!("picture {name}"));
	// 16 bits are worth four times the memory for heights and directions, not for colours of a screen
	let (w, h, pixels) = if bytes.starts_with(&[0x76, 0x2f, 0x31, 0x01]) || space == ColorSpace::Data {
		read()?
	} else {
		let i = r3d_nodes::commands::read_picture(bytes).with_context(|| format!("picture {name}"))?;
		let float = matches!(i.color(), image::ColorType::Rgb32F | image::ColorType::Rgba32F);
		(i.width() as i32, i.height() as i32, if float { Pixels::F32(i.into_rgba32f().into_raw().into()) } else { Pixels::U8(i.into_rgba8().into_raw().into()) })
	};
	let color_space = if matches!(pixels, Pixels::F32(_)) && space != ColorSpace::Data { ColorSpace::Linear } else { space };
	Ok(doc.add(Image { name: name.into(), path: path.into(), source: ImageSource::File, color_space, width: w, height: h, packed: true, pixels, ..Default::default() }))
}
pub fn image_file(doc: &mut Document, p: &Path, space: ColorSpace) -> Result<Id<Image>> {
	let full = p.display().to_string();
	if let Some((i, _)) = doc.images.iter().find(|(_, i)| i.path == full && i.color_space == space) {
		return Ok(i);
	}
	let b = std::fs::read(p).with_context(|| full.clone())?;
	image(doc, &p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), &b, &full, space)
}
/// 8 bit RGBA of an image, wherever its pixels are.
pub fn pixels(i: &Image) -> Result<(u32, u32, Vec<u8>)> {
	let enc = |v: f32| {
		let v = v.clamp(0.0, 1.0);
		let s = if i.color_space == ColorSpace::Data { v } else if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
		(s * 255.0 + 0.5) as u8
	};
	Ok(match &i.pixels {
		Pixels::U8(b) => (i.width as u32, i.height as u32, b.to_vec()),
		Pixels::F32(b) => (i.width as u32, i.height as u32, b.as_chunks::<4>().0.iter().flat_map(|p| [enc(p[0]), enc(p[1]), enc(p[2]), (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8]).collect()),
		Pixels::None if !i.path.is_empty() => {
			let x = image::open(&i.path).with_context(|| i.path.clone())?.into_rgba8();
			(x.width(), x.height(), x.into_raw())
		}
		Pixels::None => {
			let c = i.generated_color;
			let (w, h) = (i.width.max(1) as u32, i.height.max(1) as u32);
			(w, h, [enc(c.x), enc(c.y), enc(c.z), (c.w * 255.0) as u8].repeat((w * h) as usize))
		}
	})
}
pub fn png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
	let mut b = std::io::Cursor::new(Vec::new());
	let opaque = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
	if opaque {
		let rgb: Vec<u8> = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
		image::write_buffer_with_format(&mut b, &rgb, w, h, image::ExtendedColorType::Rgb8, image::ImageFormat::Png)?;
	} else {
		image::write_buffer_with_format(&mut b, rgba, w, h, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)?;
	}
	Ok(b.into_inner())
}

/// First index of every distinct point. `extra` keeps points apart that only look the same.
pub fn same_points<K: std::hash::Hash + Eq>(n: usize, key: impl Fn(usize) -> K + Sync) -> (Vec<u32>, Vec<u32>) {
	if n > 30_000 {
		// every part looks at its share of the points; then numbers are given in order
		const PARTS: usize = 24;
		let hash: Vec<u64> = (0..n).into_par_iter().with_min_len(8192).map(|i| std::hash::BuildHasher::hash_one(&rustc_hash::FxBuildHasher, key(i))).collect();
		let like: Vec<AtomicU32> = (0..n as u32).into_par_iter().with_min_len(1 << 16).map(AtomicU32::new).collect();
		(0..PARTS).into_par_iter().for_each(|p| {
			let mut seen: FxHashMap<K, u32> = FxHashMap::default();
			seen.reserve(n / PARTS);
			for i in (0..n).filter(|i| (hash[*i] >> 40) as usize % PARTS == p) {
				let f = *seen.entry(key(i)).or_insert(i as u32);
				if f != i as u32 {
					like[i].store(f, Ordering::Relaxed);
				}
			}
		});
		let (mut map, mut first) = (Vec::with_capacity(n), Vec::new());
		for (i, l) in like.iter().enumerate() {
			let l = l.load(Ordering::Relaxed) as usize;
			map.push(if l == i {
				first.push(i as u32);
				first.len() as u32 - 1
			} else {
				map[l]
			});
		}
		return (map, first);
	}
	let mut seen: FxHashMap<K, u32> = FxHashMap::default();
	seen.reserve(n);
	let (mut map, mut first) = (Vec::with_capacity(n), Vec::new());
	for i in 0..n {
		let k = *seen.entry(key(i)).or_insert_with(|| {
			first.push(i as u32);
			first.len() as u32 - 1
		});
		map.push(k);
	}
	(map, first)
}
/// -0 and 0 are the same place.
pub fn bits(p: Vec3) -> [u32; 3] {
	(p + 0.0).to_array().map(f32::to_bits)
}

/// Normals of a file become sharp edges where that says the same; only unusual ones are kept as they are.
pub fn normals_to_edges(m: &mut Mesh, normals: Vec<Vec3>) {
	if normals.len() != m.corners() || m.faces() == 0 {
		return;
	}
	let normals: Vec<Vec3> = normals.into_iter().map(|n| n.normalize_or_zero()).collect();
	let (ne, nf) = (m.edges.len(), m.faces());
	let mut flat = vec![1u8; nf];
	for f in 0..nf {
		let n = m.face_normal(f);
		if m.face_range(f).any(|c| normals[c].dot(n) < 0.9995) {
			flat[f] = 0;
		}
	}
	if flat.iter().all(|f| *f == 1) {
		m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(flat.into()));
		return;
	}
	// an edge is sharp where the two faces do not agree on the normal at one of its ends
	let mut at: Vec<[Vec3; 2]> = vec![[Vec3::NAN; 2]; ne];
	let mut sharp = vec![0u8; ne];
	for f in 0..nf {
		let r = m.face_range(f);
		for c in r.clone() {
			let d = if c + 1 == r.end { r.start } else { c + 1 };
			let e = m.corner_edges[c] as usize;
			let here = if m.edges[e][0] == m.corner_verts[c] { [normals[c], normals[d]] } else { [normals[d], normals[c]] };
			if at[e][0].is_nan() {
				at[e] = here;
			} else if at[e][0].dot(here[0]) < 0.9995 || at[e][1].dot(here[1]) < 0.9995 {
				sharp[e] = 1;
			}
		}
	}
	if sharp.iter().any(|s| *s != 0) {
		m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool(sharp.into()));
	}
	let off = r3d_geom::normals::corner_normals(m).map_or(usize::MAX, |mine| mine.iter().zip(&normals).filter(|(a, b)| b.length_squared() > 0.5 && a.dot(**b) < 0.995).count());
	if off > m.corners() / 50 {
		m.attrs.remove(attr::SHARP_EDGE);
		m.set_attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(normals.into()));
	}
}

/// One evaluated mesh for a format without a scene graph.
pub struct Body {
	pub name: String,
	pub matrix: Mat4,
	pub mesh: Mesh,
	/// a normal per corner
	pub normals: Vec<Vec3>,
	pub materials: Vec<Option<Id<Material>>>,
}
#[derive(Clone, Debug)]
pub struct Take {
	pub selected: bool,
	pub modifiers: bool,
	pub frame: Option<f64>,
}
/// Everything visible, after modifiers, instances included.
pub fn bodies(doc: &Document, t: &Take) -> Result<Vec<Body>> {
	let time = t.frame.unwrap_or(doc.active_scene().frame);
	let mut d = doc.clone();
	if !t.modifiers {
		let ids: Vec<Id<Object>> = d.objects.iter().filter(|o| !o.1.modifiers.is_empty()).map(|o| o.0).collect();
		for o in ids {
			d.objects.get_mut(o).unwrap().modifiers.clear();
		}
	}
	let s = Evaluator::new().scene(&d, &Options { time, render: true, aspect: 1.0, camera: Id::NONE });
	let mut out = Vec::new();
	for i in s.instances.iter().filter(|i| i.volume.is_none()) {
		let Some(o) = doc.objects.get(i.root).or_else(|| doc.objects.get(i.object)) else { continue };
		if t.selected && !o.selected {
			continue;
		}
		let mesh = i.mesh.whole().into_owned();
		let normals = r3d_geom::normals::corner_normals(&mesh).unwrap_or_else(|| (0..mesh.faces()).flat_map(|f| std::iter::repeat_n(mesh.face_normal(f), mesh.face_range(f).len())).collect());
		out.push(Body { name: doc.objects.get(i.object).map(|o| o.name.clone()).unwrap_or_default(), matrix: i.matrix, mesh, normals, materials: i.materials.clone() });
	}
	if out.is_empty() {
		bail!("{}", if t.selected { "nothing with a surface is selected" } else { "there is nothing with a surface in the scene" });
	}
	Ok(out)
}
/// A mirrored object turns its faces inside out.
pub fn flipped(m: &Mat4) -> bool {
	m.determinant() < 0.0
}
/// Text for `n` things, made by all cores: pieces in order.
pub fn lines(n: usize, f: impl Fn(&mut String, usize) + Sync) -> Vec<String> {
	const STEP: usize = 8192;
	(0..n.div_ceil(STEP))
		.into_par_iter()
		.map(|k| {
			let mut s = String::with_capacity(STEP * 32);
			(k * STEP..((k + 1) * STEP).min(n)).for_each(|i| f(&mut s, i));
			s
		})
		.collect()
}
/// Write to a file beside it first, so that a failure leaves the old one alone.
pub fn write(p: &Path, b: &[u8]) -> Result<()> {
	write_parts(p, &[b])
}
pub fn write_parts(p: &Path, b: &[impl AsRef<[u8]>]) -> Result<()> {
	if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d)?;
	}
	let mut t: PathBuf = p.to_path_buf();
	t.set_file_name(format!(".{}.part", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
	let put = || -> std::io::Result<()> {
		let mut f = std::fs::File::create(&t)?;
		b.iter().try_for_each(|b| std::io::Write::write_all(&mut f, b.as_ref()))
	};
	put().with_context(|| p.display().to_string())?;
	std::fs::rename(&t, p).with_context(|| p.display().to_string())
}
pub fn stem(p: &Path) -> String {
	p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Import".into())
}
