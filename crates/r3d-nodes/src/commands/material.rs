//! `material.*`: new, ready made, from pictures, slots.
use super::*;
use crate::graph::BuildOptions;
use r3d_core::command::NoParams;
use r3d_core::{AttrData, ColorSpace, Domain, Image, ImageSource, Mesh, Pixels, attr};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Map;
use std::path::{Path, PathBuf};

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct New {
	/// Name of the material
	name: String,
	/// Inputs of its Principled surface: `{"Base Color": "#aa3322", "Roughness": 0.3, "Metallic": 1}`
	set: Map<String, Json>,
	/// Give it to the objects at once
	assign: bool,
	/// Objects that get it. Empty: the selected objects
	objects: Vec<String>,
	/// Slot of the objects
	slot: u32,
}
impl Default for New {
	fn default() -> Self {
		New { name: "Material".into(), set: Map::new(), assign: true, objects: Vec::new(), slot: 0 }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Library {
	/// Name of the preset: `White Marble`, `Rusty Iron`, `Oak`. Empty: list them
	preset: String,
	/// List only this category: metal, paint, wood, stone, masonry, ground, fabric, leather, organic, glass, liquid, plastic, ceramic, light, stylised, watch
	category: String,
	/// Name of the material; empty = the name of the preset
	name: String,
	/// Size of the pattern: 1 suits things about one unit across. For watch finishes: units per millimetre
	size: f32,
	/// Where the pattern sits: Object, Generated or UV
	coordinates: String,
	/// Give it to the objects at once
	assign: bool,
	/// Objects that get it. Empty: the selected objects
	objects: Vec<String>,
	/// Slot of the objects
	slot: u32,
}
impl Default for Library {
	fn default() -> Self {
		Library { preset: String::new(), category: String::new(), name: String::new(), size: 1.0, coordinates: "Object".into(), assign: true, objects: Vec::new(), slot: 0 }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct CopyMat {
	/// Material to copy; empty = the active one of the active object
	material: String,
	/// Name of the copy
	name: String,
	/// Put the copy where the original was on these objects. Empty: only make the copy
	objects: Vec<String>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct CopyTo {
	/// Object whose materials are taken; empty = the active object
	from: String,
	/// Objects that get them. Empty: the other selected objects
	objects: Vec<String>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct FromTextures {
	/// Folder with the pictures of one material; what each one is follows from its name (`..._Roughness.png`, `..._nor_gl.jpg`, `..._1001.exr`)
	folder: String,
	/// Pictures by role instead: base_color, roughness, gloss, metallic, normal, height, ao, emission, opacity, specular, transmission, orm
	files: Map<String, Json>,
	/// Name of the material; empty = from the file names
	name: String,
	/// Repeats of the texture
	scale: f32,
	/// flat uses the UV map; box needs none
	projection: String,
	/// Depth of the height map in scene units; bump by default
	height: f32,
	/// Move the surface itself instead of only shading it
	displace: bool,
	/// The green channel of the normal map points down (DirectX); found from the name when not given
	flip_green: Option<bool>,
	/// Give it to the objects at once
	assign: bool,
	/// Objects that get it. Empty: the selected objects
	objects: Vec<String>,
}
impl Default for FromTextures {
	fn default() -> Self {
		FromTextures { folder: String::new(), files: Map::new(), name: String::new(), scale: 1.0, projection: "flat".into(), height: 0.02, displace: false, flip_green: None, assign: true, objects: Vec::new() }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Faces {
	/// Object; empty = the active one
	object: String,
	/// Material that gets the faces; it takes a new slot when it has none
	material: String,
	/// Slot instead of a material
	slot: Option<u32>,
	/// Face numbers. Empty: the selected faces
	faces: Vec<u32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Slot {
	/// Object; empty = the active one
	object: String,
	/// Number of the slot, from 0
	slot: u32,
	/// New place of the slot (material.move_slot)
	to: u32,
}
#[derive(Deserialize, JsonSchema)]
struct Replace {
	/// Material that is taken off everything
	from: String,
	/// Material that takes its place
	to: String,
}

fn find(d: &Document, n: &str) -> Result<Id<Material>> {
	if n.is_empty() {
		let r = find_tree(d, "")?;
		return r.id().context("the active object has no material");
	}
	let n = n.strip_prefix("materials/").unwrap_or(n);
	d.find::<Material>(n).with_context(|| format!("no material '{n}'"))
}
/// The list of material slots of an object's data.
fn slots(d: &mut Document, r: DataRef) -> Option<&mut Vec<Id<Material>>> {
	Some(match r.kind {
		DataKind::Mesh => &mut d.meshes.get_mut(r.id()?)?.materials,
		DataKind::Curve => &mut d.curves.get_mut(r.id()?)?.materials,
		DataKind::Hair => &mut d.hairs.get_mut(r.id()?)?.materials,
		DataKind::Volume => &mut d.volumes.get_mut(r.id()?)?.materials,
		DataKind::Drawing => &mut d.drawings.get_mut(r.id()?)?.materials,
		_ => return None,
	})
}
fn assign(s: &mut Session, m: Id<Material>, objects: &[String], slot: u32) -> Vec<String> {
	// a new material without anything selected is fine
	let l = s.targets(objects).unwrap_or_default();
	let mut out = Vec::new();
	for o in l {
		let x = s.doc.objects.get(o).unwrap();
		let (Some(r), name, own) = (x.data, x.name.clone(), x.material_slots.get(slot as usize).is_some_and(|m| *m != Id::NONE)) else { continue };
		if let Some(l) = slots(&mut s.doc, r) {
			if l.len() <= slot as usize {
				l.resize(slot as usize + 1, Id::NONE);
			}
			l[slot as usize] = m;
			if own {
				s.doc.objects.get_mut(o).unwrap().material_slots[slot as usize] = Id::NONE;
			}
			out.push(name);
		}
	}
	out
}
fn done(s: &mut Session, m: Id<Material>, give: bool, objects: &[String], slot: u32) -> Result<Json> {
	if give && !objects.is_empty() {
		s.targets(objects)?;
	}
	let on = if give { assign(s, m, objects, slot) } else { Vec::new() };
	Ok(json!({ "material": s.doc.get(m).unwrap().name, "path": s.doc.path_of(m.into()), "objects": on }))
}

/// Pixels of a picture file with colours.
pub fn load_pixels(p: &Path) -> Result<(i32, i32, Pixels)> {
	load_pixels_as(p, ColorSpace::Srgb)
}
/// Pixels of a picture file. More than 8 bits become floats: linear light, or the plain numbers when the file holds no
/// colours for a screen.
pub fn load_pixels_as(p: &Path, space: ColorSpace) -> Result<(i32, i32, Pixels)> {
	let b = std::fs::read(p).with_context(|| p.display().to_string())?;
	pixels_from(&b, space).with_context(|| p.display().to_string())
}
/// A picture of any size as its file holds it. TGA is the one kind of file that does not say what it is.
pub fn read_picture(b: &[u8]) -> Result<image::DynamicImage> {
	let mut r = image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format()?;
	let known = r.format().is_some();
	if !known {
		r.set_format(image::ImageFormat::Tga);
	}
	r.no_limits();
	let im = r.decode();
	if known { Ok(im?) } else { im.ok().context("the image format could not be determined") }
}
/// The same from the bytes of the file.
pub fn pixels_from(b: &[u8], space: ColorSpace) -> Result<(i32, i32, Pixels)> {
	if b.starts_with(&[0x76, 0x2f, 0x31, 0x01]) {
		return light(b);
	}
	let im = read_picture(b)?;
	let (w, h) = (im.width() as i32, im.height() as i32);
	if matches!(im.color(), image::ColorType::L16 | image::ColorType::La16 | image::ColorType::Rgb16 | image::ColorType::Rgba16) {
		let light: Vec<f32> = (0..=65535u32)
			.map(|v| {
				let v = v as f32 / 65535.0;
				if space != ColorSpace::Srgb { v } else if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
			})
			.collect();
		let v: Vec<f32> = im.into_rgba16().as_raw().as_chunks::<4>().0.iter().flat_map(|c| [light[c[0] as usize], light[c[1] as usize], light[c[2] as usize], c[3] as f32 / 65535.0]).collect();
		return Ok((w, h, Pixels::F32(v.into())));
	}
	let deep = matches!(im.color(), image::ColorType::Rgb32F | image::ColorType::Rgba32F);
	Ok((w, h, if deep { Pixels::F32(im.into_rgba32f().into_raw().into()) } else { Pixels::U8(im.into_rgba8().into_raw().into()) }))
}

/// The same OpenEXR file with its table of places, when that was never filled in: pictures packed into .blend files without a
/// file have only zeros there. The blocks follow each other, so their sizes tell where they are.
fn mend(b: &[u8]) -> Option<Vec<u8>> {
	let int = |at: usize| b.get(at..at + 4).map(|v| i32::from_le_bytes([v[0], v[1], v[2], v[3]]));
	let word = |at: usize| b.get(at..)?.iter().position(|c| *c == 0).map(|n| (&b[at..at + n], at + n + 1));
	// one part of scan lines, not deep
	if int(4)? & 0x1a00 != 0 {
		return None;
	}
	let (mut at, mut lines, mut rows) = (8, 1, 0);
	while b.get(at)? != &0 {
		let (name, next) = word(at)?;
		let (_, next) = word(next)?;
		let v = next + 4;
		match name {
			b"compression" => lines = *[1, 1, 1, 16, 32, 16, 32, 32, 32, 256].get(*b.get(v)? as usize)?,
			b"dataWindow" => rows = (int(v + 12)? - int(v + 4)? + 1).max(0) as usize,
			_ => {}
		}
		at = v + usize::try_from(int(next)?).ok()?;
	}
	let (table, blocks) = (at + 1, rows.div_ceil(lines));
	if b.get(table..table + blocks * 8)?.iter().any(|v| *v != 0) {
		return None;
	}
	let mut out = b.to_vec();
	let mut p = table + blocks * 8;
	for k in 0..blocks {
		out[table + k * 8..][..8].copy_from_slice(&(p as u64).to_le_bytes());
		p += 8 + usize::try_from(int(p + 4)?).ok()?;
	}
	Some(out)
}

/// An OpenEXR picture: the colours of its first layer that has any, or its first channel as grey.
fn light(b: &[u8]) -> Result<(i32, i32, Pixels)> {
	use exr::prelude::*;
	let whole = mend(b);
	let im = read().no_deep_data().largest_resolution_level().all_channels().all_layers().all_attributes().from_buffered(std::io::Cursor::new(whole.as_deref().unwrap_or(b)))?;
	let last = |c: &AnyChannel<FlatSamples>| c.name.to_string().rsplit('.').next().unwrap_or_default().to_uppercase();
	let l = im.layer_data.iter().find(|l| l.channel_data.list.iter().any(|c| last(c) == "R")).or(im.layer_data.first()).context("the file has no layers")?;
	let list = &l.channel_data.list;
	let front = list.iter().find(|c| last(c) == "R").map(|c| c.name.to_string()).map(|n| n[..n.len() - 1].to_string()).unwrap_or_default();
	let find = |n: &str| list.iter().find(|c| c.name.to_string() == format!("{front}{n}")).or_else(|| list.iter().find(|c| c.name.to_string().eq_ignore_ascii_case(&format!("{front}{n}"))));
	let grey = find("R").or_else(|| find("Y")).or_else(|| list.first()).context("the file has no channels")?;
	let four = [Some(grey), find("G").or(Some(grey)), find("B").or(Some(grey)), find("A")];
	let n = l.size.area();
	let mut v = vec![1f32; n * 4];
	for (k, c) in four.iter().enumerate() {
		let Some(c) = c else { continue };
		v.iter_mut().skip(k).step_by(4).zip(c.sample_data.values_as_f32()).for_each(|(o, x)| *o = x);
	}
	Ok((l.size.width() as i32, l.size.height() as i32, Pixels::F32(v.into())))
}

/// What a picture is for, from the words in its file name.
fn role(stem: &str) -> Option<&'static str> {
	const WORDS: [(&str, &[&str]); 12] = [
		("orm", &["orm", "arm", "occlusionroughnessmetallic", "aorm", "aorma"]),
		("base_color", &["basecolor", "base", "albedo", "diffuse", "diff", "dif", "color", "colour", "col", "alb", "bc"]),
		("roughness", &["roughness", "rough", "rgh", "rou"]),
		("gloss", &["gloss", "glossiness", "glossy", "smoothness", "gls"]),
		("metallic", &["metallic", "metalness", "metal", "met", "mtl"]),
		("normal", &["normal", "normalgl", "normaldx", "nor", "norm", "nrm", "nml", "nm"]),
		("height", &["height", "displacement", "disp", "depth", "bump", "hgt"]),
		("ao", &["ao", "ambientocclusion", "ambient", "occlusion", "occ"]),
		("emission", &["emission", "emissive", "emit", "glow", "emi"]),
		("opacity", &["opacity", "alpha", "transparency", "mask", "cutout"]),
		("specular", &["specular", "spec", "spc", "reflection", "refl"]),
		("transmission", &["transmission", "translucency", "translucent"]),
	];
	// CamelCase and every separator part words; the last word that means something counts
	let mut words: Vec<String> = vec![String::new()];
	let mut low = false;
	for c in stem.chars() {
		if !c.is_alphanumeric() || (c.is_uppercase() && low) {
			words.push(String::new());
		}
		low = c.is_lowercase() || c.is_ascii_digit();
		if c.is_alphanumeric() {
			words.last_mut().unwrap().extend(c.to_lowercase());
		}
	}
	words.retain(|w| !w.is_empty());
	let look = |w: &str| WORDS.iter().find(|x| x.1.contains(&w)).map(|x| x.0);
	for i in (0..words.len()).rev() {
		if i > 0 && let Some(r) = look(&format!("{}{}", words[i - 1], words[i])) {
			return Some(r);
		}
		if let Some(r) = look(&words[i]) {
			return Some(r);
		}
	}
	None
}
/// `name.1001.png` or `name_1001.png`: the name with `<UDIM>` and the number.
fn udim(stem: &str) -> Option<(String, i32)> {
	let at = stem.len().checked_sub(4).filter(|a| stem.is_char_boundary(*a))?;
	let n: i32 = stem[at..].parse().ok()?;
	((1001..=1099).contains(&n) && matches!(stem[..at].chars().last(), Some('.' | '_' | '-'))).then(|| (stem[..at].trim_end_matches(['.', '_', '-']).into(), n))
}
/// Load pictures as one image, with its other tiles beside it.
fn picture(doc: &mut Document, files: &[(i32, PathBuf)], color: bool) -> Result<Id<Image>> {
	let mut first = None;
	for (tile, p) in files {
		let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		let path = p.to_string_lossy().replace('\\', "/");
		if let Some((id, _)) = doc.images.iter().find(|(_, i)| i.path == path) {
			first = first.or(Some(id));
			continue;
		}
		let space = if color { ColorSpace::Srgb } else { ColorSpace::Data };
		let (width, height, pixels) = load_pixels_as(p, space)?;
		let mut im = Image { name: if files.len() > 1 { format!("{}.{tile}", stem(&name)) } else { name }, path, color_space: space, width, height, pixels, ..Default::default() };
		if files.len() > 1 && first.is_none() {
			im.source = ImageSource::Tiled;
			im.tiles = files.iter().map(|f| f.0).collect();
		}
		let id = doc.add(im);
		first = first.or(Some(id));
	}
	first.context("no picture")
}

fn from_textures(s: &mut Session, a: FromTextures) -> Result<Json> {
	let mut found: std::collections::BTreeMap<&'static str, Vec<(i32, PathBuf)>> = Default::default();
	let mut title = a.name.clone();
	let mut skipped = Vec::new();
	const ROLES: [&str; 12] = ["base_color", "roughness", "gloss", "metallic", "normal", "height", "ao", "emission", "opacity", "specular", "transmission", "orm"];
	for (k, v) in &a.files {
		let r = ROLES.iter().find(|r| *r == k).with_context(|| format!("'{k}' is not one of {}", ROLES.join(", ")))?;
		found.insert(r, vec![(1001, s.abs_path(v.as_str().with_context(|| format!("{k}: a file path"))?))]);
	}
	if !a.folder.is_empty() {
		let dir = s.abs_path(&a.folder);
		let mut list: Vec<PathBuf> = std::fs::read_dir(&dir).with_context(|| dir.display().to_string())?.filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|e| ["png", "jpg", "jpeg", "tga", "bmp", "tif", "tiff", "webp", "hdr", "exr"].contains(&e.to_string_lossy().to_lowercase().as_str()))).collect();
		list.sort();
		for p in list {
			let st = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
			let (base, tile) = udim(&st).unwrap_or((st.clone(), 1001));
			match role(&base) {
				Some(r) => {
					let l = found.entry(r).or_default();
					// of several normal maps the OpenGL one is right without turning
					let dx = |p: &Path| p.to_string_lossy().to_lowercase().contains("dx");
					match l.iter().position(|x| x.0 == tile) {
						Some(i) if r == "normal" && dx(&l[i].1) && !dx(&p) => l[i].1 = p,
						Some(_) => skipped.push(st),
						None => l.push((tile, p)),
					}
					if title.is_empty() {
						title = base.split(['_', '-', '.', ' ']).take_while(|w| role(w).is_none() && !w.is_empty()).collect::<Vec<_>>().join(" ");
					}
				}
				None => skipped.push(st),
			}
		}
	}
	if found.is_empty() {
		bail!("no texture found{}", if skipped.is_empty() { "; give `folder` or `files`".into() } else { format!(": the names of {} say nothing about what they are", skipped.join(", ")) });
	}
	let mut nodes = json!({
		"Out": ["output_material", {"Surface": "@Surface"}],
		"Surface": "bsdf_principled",
		"Coord": "tex_coord",
		"Size": ["mapping", {"Vector": if a.projection == "box" { "@Coord.Object" } else { "@Coord.UV" }, "Scale": [a.scale, a.scale, a.scale]}],
	});
	let mut set = Map::new();
	let mut used = Map::new();
	let dx = found.get("normal").is_some_and(|l| {
		let n = l[0].1.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
		n.contains("dx") || n.contains("directx")
	});
	for (r, files) in &found {
		let id = picture(&mut s.doc, files, matches!(*r, "base_color" | "emission" | "specular"))?;
		let node = match *r {
			"base_color" => "Base Color",
			"ao" => "Occlusion",
			"orm" => "Packed",
			x => x,
		};
		let mut c = node.chars();
		let node: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
		used.insert(r.to_string(), json!(files.iter().map(|f| f.1.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>()));
		nodes[&node] = json!(["tex_image", {"image": s.doc.path_of(id.into()), "Vector": "@Size", "projection": if a.projection == "box" { "box" } else { "flat" }}]);
		let col = format!("@{node}.Color");
		match *r {
			"base_color" => {
				set.insert("Base Color".into(), json!(col));
			}
			"roughness" => {
				set.insert("Roughness".into(), json!(col));
			}
			"gloss" => {
				nodes["Invert"] = json!(["invert", {"Color": col}]);
				if !found.contains_key("roughness") {
					set.insert("Roughness".into(), json!("@Invert"));
				}
			}
			"metallic" => {
				set.insert("Metallic".into(), json!(col));
			}
			"normal" => {
				nodes["Normal Map"] = json!(["normal_map", {"Color": col, "flip_green": a.flip_green.unwrap_or(dx)}]);
			}
			"emission" => {
				set.insert("Emission Color".into(), json!(col));
				set.insert("Emission Strength".into(), json!(1.0));
			}
			"opacity" => {
				set.insert("Alpha".into(), json!(col));
			}
			"specular" => {
				set.insert("Specular Tint".into(), json!(col));
			}
			"transmission" => {
				set.insert("Transmission Weight".into(), json!(col));
			}
			"orm" => {
				nodes["Parts"] = json!(["separate_color", {"Color": col}]);
				if !found.contains_key("roughness") {
					set.insert("Roughness".into(), json!("@Parts.Green"));
				}
				if !found.contains_key("metallic") {
					set.insert("Metallic".into(), json!("@Parts.Blue"));
				}
			}
			_ => {}
		}
	}
	// occlusion darkens the colour a little, as light from all sides does not see it
	let ao = if found.contains_key("ao") { Some("@Occlusion.Color") } else if found.contains_key("orm") { Some("@Parts.Red") } else { None };
	if let (Some(ao), Some(c)) = (ao, set.get("Base Color").cloned()) {
		nodes["Shade"] = json!(["mix", {"blend": "multiply", "Fac": 0.5, "A": c, "B": ao}]);
		set.insert("Base Color".into(), json!("@Shade"));
	}
	let bent = found.contains_key("normal").then_some("@Normal Map");
	if found.contains_key("height") {
		if a.displace {
			nodes["Displacement"] = json!(["displacement", {"Height": "@Height.Color", "Scale": a.height}]);
			nodes["Out"][1]["Displacement"] = json!("@Displacement");
		} else if bent.is_none() {
			nodes["Bump"] = json!(["bump", {"Height": "@Height.Color", "Distance": a.height}]);
			set.insert("Normal".into(), json!("@Bump"));
		}
	}
	if let Some(b) = bent {
		set.insert("Normal".into(), json!(b));
	}
	nodes["Surface"] = json!(["bsdf_principled", set]);
	let mut m = Material { name: if title.trim().is_empty() { "Textured".into() } else { title.trim().into() }, ..Default::default() };
	if a.displace {
		m.displacement = r3d_core::DisplacementMode::Both;
	}
	if found.contains_key("opacity") {
		m.alpha_mode = r3d_core::AlphaMode::Clip;
	}
	graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": nodes }), BuildOptions { clear: true, layout: true })?;
	let m = s.doc.add(m);
	let mut j = done(s, m, a.assign, &a.objects, 0)?;
	j["used"] = Json::Object(used);
	if !skipped.is_empty() {
		j["skipped"] = json!(skipped);
	}
	Ok(j)
}

pub fn register(r: &mut Registry) {
	r.add::<New, _, _>("material.new", "New Material", "A material with a Principled surface, given to the selected objects.", |s, a| {
		let mut m = Material { name: a.name.clone(), ..Default::default() };
		graph::build(&s.doc, &mut m.nodes, &json!({"nodes": {"Surface": ["bsdf_principled", a.set], "Material Output": ["output_material", {"Surface": "@Surface"}]}}), BuildOptions { clear: true, layout: true })?;
		let p = m.nodes.find("Surface").unwrap().inputs.clone();
		let get = |k: &str| p.get(k).cloned().unwrap_or_default();
		(m.viewport_color, m.viewport_metallic, m.viewport_roughness) = (get("Base Color").vec4(), get("Metallic").f32(), get("Roughness").f32());
		let id = s.doc.add(m);
		done(s, id, a.assign, &a.objects, a.slot)
	})
	.menu("Material");
	r.add::<Library, _, _>("material.library", "Material Library", "About a hundred ready materials made of formulas: metal, wood, stone, cloth, glass, skin and more. Without a name it lists them.", |s, mut a| {
		// asked for by the name it should have
		if a.preset.is_empty() && !a.name.is_empty() {
			a.preset = a.name.clone();
		}
		if a.preset.is_empty() {
			let mut by: std::collections::BTreeMap<&str, Map<String, Json>> = Default::default();
			for p in library::presets().iter().filter(|p| a.category.is_empty() || p.category == a.category) {
				by.entry(&p.category).or_default().insert(p.name.clone(), json!(p.doc));
			}
			if by.is_empty() {
				bail!("no category '{}'", a.category);
			}
			return Ok(json!(by));
		}
		let space = ["Object", "Generated", "UV"].into_iter().find(|x| x.eq_ignore_ascii_case(&a.coordinates)).with_context(|| format!("coordinates: '{}' is not Object, Generated or UV", a.coordinates))?;
		let mut m = library::make(&s.doc, &a.preset, a.size, space)?;
		if !a.name.is_empty() {
			m.name = a.name.clone();
		}
		let id = s.doc.add(m);
		done(s, id, a.assign, &a.objects, a.slot)
	})
	.menu("Material");
	r.add::<CopyMat, _, _>("material.copy", "Copy Material", "A copy of a material under a new name, on request in the place of the original on some objects.", |s, a| {
		let m = find(&s.doc, &a.material)?;
		let mut c = s.doc.get(m).unwrap().clone();
		if !a.name.is_empty() {
			c.name = a.name.clone();
		}
		let n = s.doc.add(c);
		let mut on = Vec::new();
		if !a.objects.is_empty() {
			for o in s.targets(&a.objects)? {
				let x = s.doc.objects.get(o).unwrap();
				let (name, r) = (x.name.clone(), x.data);
				let mut hit = false;
				for k in &mut s.doc.objects.get_mut(o).unwrap().material_slots {
					if *k == m {
						(*k, hit) = (n, true);
					}
				}
				for k in r.and_then(|r| slots(&mut s.doc, r)).into_iter().flatten() {
					if *k == m {
						(*k, hit) = (n, true);
					}
				}
				if hit {
					on.push(name);
				}
			}
		}
		Ok(json!({ "material": s.doc.get(n).unwrap().name, "objects": on }))
	})
	.menu("Material");
	r.add::<CopyTo, _, _>("material.copy_to_selected", "Copy Materials to Selected", "Give the materials of one object to others.", |s, a| {
		let from = s.object(&a.from)?;
		let list: Vec<Id<Material>> = (0..256).map_while(|i| s.doc.material_in(s.doc.objects.get(from).unwrap(), i)).collect();
		let to: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|o| *o != from).collect();
		if to.is_empty() {
			bail!("select the objects that get the materials too");
		}
		let mut n = 0;
		for o in to {
			s.doc.objects.get_mut(o).unwrap().material_slots.clear();
			if let Some(l) = s.doc.objects.get(o).unwrap().data.and_then(|r| slots(&mut s.doc, r)) {
				*l = list.clone();
				n += 1;
			}
		}
		Ok(json!({ "objects": n }))
	})
	.menu("Material");
	r.add::<FromTextures, _, _>("material.from_textures", "Material from Textures", "A PBR material from a folder of pictures; colour, roughness, normal, height and the others are told apart by their names. UDIM tiles are understood.", from_textures).menu("Material");
	r.add::<Faces, _, _>("material.assign_faces", "Assign to Faces", "Give a material to some faces of a mesh.", |s, a| {
		let o = s.object(&a.object)?;
		let me: Id<Mesh> = s.doc.objects.get(o).unwrap().data_id().context("this is not a mesh")?;
		let slot = match a.slot {
			Some(k) => k as usize,
			None => {
				let m = find(&s.doc, &a.material)?;
				let l = &mut s.doc.meshes.get_mut(me).unwrap().materials;
				match l.iter().position(|x| *x == m) {
					Some(i) => i,
					None => {
						l.push(m);
						l.len() - 1
					}
				}
			}
		};
		let me = s.doc.meshes.get_mut(me).unwrap();
		if slot >= me.materials.len() {
			bail!("there is no slot {slot}; the mesh has {}", me.materials.len());
		}
		let n = me.faces();
		let faces: Vec<u32> = if a.faces.is_empty() { me.bools(attr::SEL_FACE).map(|b| (0..n as u32).filter(|i| b[*i as usize] != 0).collect()).unwrap_or_default() } else { a.faces };
		if faces.is_empty() {
			bail!("no faces are named and none are selected");
		}
		if let Some(f) = faces.iter().find(|f| **f as usize >= n) {
			bail!("there is no face {f}; the mesh has {n}");
		}
		let mut v: Vec<i32> = match me.attrs.get(attr::MATERIAL).map(|a| &a.data) {
			Some(AttrData::I32(v)) => v.to_vec(),
			_ => vec![0; n],
		};
		faces.iter().for_each(|f| v[*f as usize] = slot as i32);
		me.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(v.into()));
		Ok(json!({ "slot": slot, "faces": faces.len() }))
	})
	.menu("Material");
	r.add::<Slot, _, _>("material.add_slot", "Add Slot", "Add an empty material slot.", |s, a| {
		let o = s.object(&a.object)?;
		let l = s.doc.objects.get(o).unwrap().data.and_then(|r| slots(&mut s.doc, r)).context("this object takes no materials")?;
		l.push(Id::NONE);
		Ok(json!({ "slot": l.len() - 1 }))
	});
	r.add::<Slot, _, _>("material.remove_slot", "Remove Slot", "Take a material slot away; its faces go to the first one.", |s, a| {
		let o = s.object(&a.object)?;
		let r = s.doc.objects.get(o).unwrap().data.context("this object takes no materials")?;
		let l = slots(&mut s.doc, r).context("this object takes no materials")?;
		let k = a.slot as usize;
		if k >= l.len() {
			bail!("there is no slot {k}");
		}
		l.remove(k);
		reslot(&mut s.doc, r, |i| if i == k { 0 } else if i > k { i - 1 } else { i });
		Ok(())
	});
	r.add::<Slot, _, _>("material.move_slot", "Move Slot", "Change the order of the material slots; faces keep their material.", |s, a| {
		let o = s.object(&a.object)?;
		let r = s.doc.objects.get(o).unwrap().data.context("this object takes no materials")?;
		let l = slots(&mut s.doc, r).context("this object takes no materials")?;
		let (x, y) = (a.slot as usize, a.to as usize);
		if x >= l.len() || y >= l.len() {
			bail!("there are {} slots", l.len());
		}
		let m = l.remove(x);
		l.insert(y, m);
		reslot(&mut s.doc, r, |i| {
			if i == x {
				y
			} else if x < i && i <= y {
				i - 1
			} else if y <= i && i < x {
				i + 1
			} else {
				i
			}
		});
		Ok(())
	});
	r.add::<Replace, _, _>("material.replace", "Replace Material", "Put another material wherever one is used.", |s, a| {
		let (x, y) = (find(&s.doc, &a.from)?, find(&s.doc, &a.to)?);
		let mut n = 0;
		for o in s.doc.objects.ids() {
			if s.doc.objects.get(o).unwrap().material_slots.contains(&x) {
				s.doc.objects.get_mut(o).unwrap().material_slots.iter_mut().filter(|m| **m == x).for_each(|m| *m = y);
				n += 1;
			}
		}
		for k in [DataKind::Mesh, DataKind::Curve, DataKind::Hair, DataKind::Volume, DataKind::Drawing] {
			for r in s.doc.refs(k) {
				let has = match k {
					DataKind::Mesh => r.id::<Mesh>().and_then(|i| s.doc.get(i)).is_some_and(|m| m.materials.contains(&x)),
					_ => true,
				};
				if has && let Some(l) = slots(&mut s.doc, r) {
					for m in l.iter_mut().filter(|m| **m == x) {
						*m = y;
						n += 1;
					}
				}
			}
		}
		Ok(json!({ "replaced": n }))
	});
	r.add::<NoParams, _, _>("material.clean_slots", "Remove Unused Slots", "Take away material slots no face of the active mesh uses.", |s, _| {
		let (_, me) = s.active_mesh()?;
		let m = s.doc.meshes.get(me).unwrap();
		let mut used = vec![false; m.materials.len()];
		match m.attrs.get(attr::MATERIAL).map(|a| &a.data) {
			Some(AttrData::I32(v)) => v.iter().for_each(|i| {
				if let Some(u) = used.get_mut(*i as usize) {
					*u = true;
				}
			}),
			_ => {
				if let Some(u) = used.first_mut() {
					*u = true;
				}
			}
		}
		let gone = used.iter().filter(|u| !**u).count();
		if gone > 0 {
			let map: Vec<usize> = used.iter().scan(0, |n, u| { let r = *n; *n += *u as usize; Some(r) }).collect();
			let mut it = used.iter();
			s.doc.meshes.get_mut(me).unwrap().materials.retain(|_| *it.next().unwrap());
			reslot(&mut s.doc, me.into(), |i| map.get(i).copied().unwrap_or(0));
		}
		Ok(json!({ "removed": gone }))
	})
	.menu("Material");
}
fn reslot(d: &mut Document, r: DataRef, f: impl Fn(usize) -> usize) {
	if let Some(m) = r.id::<Mesh>().and_then(|i| d.get_mut(i))
		&& let Some(AttrData::I32(v)) = m.attrs.get(attr::MATERIAL).map(|a| &a.data)
	{
		let v: Vec<i32> = v.iter().map(|i| f((*i).max(0) as usize) as i32).collect();
		m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(v.into()));
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn reads_open_exr() {
		use exr::prelude::*;
		let size = (3usize, 2usize);
		let mut b = std::io::Cursor::new(Vec::new());
		Image::from_channels(size, SpecificChannels::rgb(|p: Vec2<usize>| (p.x() as f32, p.y() as f32, 4.0f32))).write().to_buffered(&mut b).unwrap();
		let (w, h, Pixels::F32(v)) = pixels_from(&b.into_inner(), ColorSpace::Linear).unwrap() else { panic!() };
		assert_eq!((w, h, &v[20..]), (3, 2, &[2.0, 1.0, 4.0, 1.0][..]));
		// the table of places left empty
		let mut b = std::io::Cursor::new(Vec::new());
		Image::from_encoded_channels(size, Encoding::UNCOMPRESSED, SpecificChannels::rgb(|p: Vec2<usize>| (p.x() as f32, p.y() as f32, 4.0f32))).write().to_buffered(&mut b).unwrap();
		let mut b = b.into_inner();
		let table = (0..b.len()).find(|p| b[*p..*p + 8] == (*p as u64 + 16).to_le_bytes()).unwrap();
		b[table..table + 16].fill(0);
		assert_eq!(pixels_from(&b, ColorSpace::Linear).unwrap().2, Pixels::F32(v));
		// one channel is grey, whatever its name is
		let mut b = std::io::Cursor::new(Vec::new());
		Image::from_channels(size, AnyChannels::sort([AnyChannel::new("height.V", FlatSamples::F32((0..6).map(|i| i as f32).collect()))].into_iter().collect())).write().to_buffered(&mut b).unwrap();
		let (_, _, Pixels::F32(v)) = pixels_from(&b.into_inner(), ColorSpace::Data).unwrap() else { panic!() };
		assert_eq!(&v[16..], &[4.0, 4.0, 4.0, 1.0, 5.0, 5.0, 5.0, 1.0]);
	}
}
