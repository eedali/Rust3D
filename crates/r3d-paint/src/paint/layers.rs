//! Commands for the layers of a material.
use super::canvas::{thick, thin};
use super::pixels::{AREA, Format, pack};
use super::texels::{self, SIDE, Texels};
use super::{compose, evaluated, slots};
use crate::skin::{self, Skin};
use crate::stroke::{Rgba, encode};
use anyhow::{Context, Result, anyhow, bail};
use glam::{Vec2, Vec4, Vec4Swizzles};
use r3d_core::*;
use r3d_nodes::field::Field;
use r3d_nodes::graph::{self, BuildOptions};
use r3d_nodes::tex::image::{Edge, Filter, Picture};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MaskOp {
	/// A mask that shows everything
	#[default]
	White,
	/// A mask that hides everything, to paint in what shall be seen
	Black,
	Invert,
	/// Brightness of the image `image`, for example a baked one (bake.run with curvature or ao)
	Image,
	/// What is masked in sculpt mode
	Sculpt,
	/// The selected faces
	Selected,
	/// Take the mask away
	Remove,
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Merge {
	/// With the layer below
	#[default]
	Down,
	/// All visible layers
	Visible,
}

params! {
	struct Setup {
		/// Name of the object; empty = the active one
		object: String,
		/// Slot of the object whose material gets the layers
		slot: u32,
		/// Name for a new material when the slot has none
		name: String = "Painted".into(),
		width: u32 = 2048,
		/// 0 = as the width
		height: u32,
		/// Any of base_color, metallic, roughness, height, emission, alpha; empty = the first four
		maps: Vec<String>,
		/// UV map; empty = the active one. A mesh without any is unwrapped
		uv: String,
		/// How far paint goes over the edges of UV islands, in pixels
		margin: u32 = 8,
		/// The first layer shows what the material shows now
		keep: bool = true,
	}
	#[derive(PartialEq)]
	struct LayerAdd {
		/// Name of the material; empty = that of the active object
		material: String,
		name: String = "Layer".into(),
		kind: LayerKind,
		/// Maps the layer changes; empty = all of the material
		maps: Vec<String>,
		/// Name of the layer it comes to lie on; empty = the active one
		above: String,
		/// Name of the group it goes into
		group: String,
		blend: BlendMode,
		opacity: f32 = 1.0,
		/// Fill: colour (#rrggbb, a name, or linear numbers) and further values
		color: Option<Rgba>,
		metallic: Option<f32>,
		roughness: Option<f32>,
		height: Option<f32>,
		emission: Option<Rgba>,
		alpha: Option<f32>,
		/// Fill: an image for the colour (or for the only map in `maps`)
		image: String,
		/// Fill: a material whose maps are taken. Needs the object it lies on
		source: String,
		/// Size of the pattern of an image
		scale: f32 = 1.0,
	}
	struct One {
		/// Name of the material; empty = that of the active object
		material: String,
		/// Name of the layer; empty = the active one
		layer: String,
	}
	struct Set {
		material: String,
		layer: String,
		/// Brushes work on this layer from now on
		active: Option<bool>,
		/// Brushes work on the mask of the active layer
		edit_mask: Option<bool>,
		name: Option<String>,
		visible: Option<bool>,
		opacity: Option<f32>,
		blend: Option<BlendMode>,
		/// Name of a group; "" = out of it
		group: Option<String>,
		/// One map only: switch it, or change its value (fill layers) and opacity
		map: String,
		on: Option<bool>,
		value: Option<Vec<f32>>,
		image: Option<String>,
		scale: Option<f32>,
	}
	struct Move {
		material: String,
		layer: String,
		/// Steps up, or down when below zero
		by: i32,
		/// Or: the layer it comes to lie on
		above: String,
	}
	struct MaskArgs {
		material: String,
		layer: String,
		op: MaskOp,
		image: String,
	}
	struct MergeArgs {
		material: String,
		layer: String,
		what: Merge,
	}
	struct MapArgs {
		material: String,
		/// base_color, metallic, roughness, height, emission or alpha
		map: String,
	}
	struct Resize {
		material: String,
		width: u32 = 2048,
		/// 0 = as the width
		height: u32,
	}
}

/// The material with layers that is meant: by name, else that of the active object.
pub fn material(s: &Session, name: &str) -> Result<Id<Material>> {
	if !name.is_empty() {
		let m = s.doc.find::<Material>(name).ok_or_else(|| anyhow!("no material '{name}'"))?;
		if s.doc.get(m).unwrap().paint.is_empty() {
			bail!("'{name}' has no paint layers; run paint.setup first");
		}
		return Ok(m);
	}
	let o = s.active()?;
	let ob = s.doc.objects.get(o).unwrap();
	(0..64).filter_map(|i| s.doc.material_in(ob, i)).find(|m| s.doc.materials.get(*m).is_some_and(|m| !m.paint.is_empty())).ok_or_else(|| anyhow!("'{}' has no material with paint layers; run paint.setup first", ob.name))
}
fn set_mut(s: &mut Session, m: Id<Material>) -> &mut PaintSet {
	&mut s.doc.materials.get_mut(m).unwrap().paint
}
fn index(p: &PaintSet, name: &str) -> Result<usize> {
	let n = if name.is_empty() { &p.active } else { name };
	p.layers.iter().position(|l| l.name == *n).ok_or_else(|| anyhow!("no layer '{n}'; there are {}", p.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ")))
}
fn free_name(p: &PaintSet, want: &str) -> String {
	r3d_core::rename::unique(if want.trim().is_empty() { "Layer" } else { want.trim() }, |n| p.layers.iter().any(|l| l.name == n))
}
fn list(p: &PaintSet) -> Json {
	json!(p.layers.iter().rev().map(|l| json!({ "name": l.name, "kind": l.kind, "group": l.group, "visible": l.visible, "opacity": l.opacity, "blend": l.blend, "maps": l.maps.iter().filter(|m| m.on).map(|m| m.name.clone()).collect::<Vec<_>>(), "masked": l.masked })).collect::<Vec<_>>())
}
fn check_map(n: &str) -> Result<&'static MapKind> {
	map_kind(n).ok_or_else(|| anyhow!("no map '{n}'; there are {}", MAPS.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")))
}
/// The mesh that wears a material, and the pixels of its layers on it.
pub fn worn(s: &mut Session, o: Id<Object>, mat: Id<Material>) -> Result<(Mesh, std::sync::Arc<Texels>, Buf<Vec2>)> {
	let m = evaluated(s, o)?;
	let p = &s.doc.materials.get(mat).unwrap().paint;
	let l: Vec<usize> = slots(&s.doc, o, &m).iter().enumerate().filter(|x| *x.1 == Some(mat)).map(|x| x.0).collect();
	let uv = texels::uv_map(&m, &p.uv).context("the mesh has no UV map; unwrap it first")?.clone();
	let t = texels::of(&m, &uv, p.width as usize, p.height as usize, p.margin.clamp(0, 64) as usize, (0, 0), Some(&l));
	Ok((m, t, uv))
}
/// Draw fields into squares.
pub fn draw(m: &Mesh, t: &Texels, uv: &Buf<Vec2>, fields: &[(Field, bool)]) -> Vec<Tiles> {
	let skin = Skin::new(m.clone(), Some(uv.clone()));
	let f: Vec<&Field> = fields.iter().map(|f| &f.0).collect();
	let l: Vec<(u32, Vec<Vec<u8>>)> = (0..t.boxes.len())
		.into_par_iter()
		.filter_map(|k| {
			let l = skin::spots(t, k);
			if l.is_empty() {
				return None;
			}
			let v = skin.evaluate(&l, &f);
			let out = v.iter().zip(fields).map(|(v, (_, color))| {
				let mut px = vec![Vec4::ZERO; AREA];
				l.iter().zip(v).for_each(|(s, c)| px[s.k as usize] = if *color { encode(c.xyz().max(glam::Vec3::ZERO).extend(1.0)) } else { c.xyz().extend(1.0) });
				pack(if *color { Format::Color } else { Format::Number }, &px)
			});
			Some((Tiles::key((k % t.cols()) as u32, (k / t.cols()) as u32), out.collect()))
		})
		.collect();
	let mut out = vec![Tiles::default(); fields.len()];
	for (k, v) in l {
		v.into_iter().zip(&mut out).for_each(|(b, t)| drop(t.0.insert(k, b.into())));
	}
	out
}
fn label(map: &str) -> &'static str {
	if map == compose::NORMAL { "Normal" } else { map_kind(map).map_or("Map", |m| m.label) }
}
fn image_for(s: &mut Session, mat: &str, map: &str, w: i32, h: i32) -> SetMap {
	let color = map_kind(map).is_some_and(|m| m.color);
	let i = Image { name: format!("{mat} {}", label(map)), source: ImageSource::Generated, color_space: if color { ColorSpace::Srgb } else { ColorSpace::Data }, width: w, height: h, packed: true, ..Default::default() };
	SetMap { name: map.into(), image: s.doc.add(i) }
}
/// Nodes that show a map, and the sockets they go into.
fn wire(s: &Session, nodes: &mut Map<String, Json>, set: &mut Map<String, Json>, m: &SetMap, uv: &str) {
	let name = format!("Paint {}", label(&m.name));
	let mut p = json!({ "image": s.doc.path_of(m.image.into()) });
	if !uv.is_empty() {
		nodes.insert("Paint UV".into(), json!(["uv_map", { "name": uv }]));
		p["Vector"] = json!("@Paint UV");
	}
	let at = json!(format!("@{name}.Color"));
	match m.name.as_str() {
		"base_color" => drop(set.insert("Base Color".into(), at)),
		"metallic" => drop(set.insert("Metallic".into(), at)),
		"roughness" => drop(set.insert("Roughness".into(), at)),
		"alpha" => drop(set.insert("Alpha".into(), at)),
		"emission" => {
			set.insert("Emission Color".into(), at);
			set.insert("Emission Strength".into(), json!(1.0));
		}
		compose::NORMAL => {
			nodes.insert("Paint Bend".into(), json!(["normal_map", { "Color": at }]));
			set.insert("Normal".into(), json!("@Paint Bend"));
		}
		// the image of the heights is there for other uses; the surface shows them through the normal map
		_ => {}
	}
	nodes.insert(name, json!(["tex_image", p]));
}
fn setup(s: &mut Session, a: Setup) -> Result<Json> {
	let o = s.object(&a.object)?;
	let name = s.doc.objects.get(o).unwrap().name.clone();
	let id = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).with_context(|| format!("'{name}' is not a mesh"))?;
	let maps: Vec<String> = if a.maps.is_empty() { ["base_color", "metallic", "roughness", "height"].map(String::from).to_vec() } else { a.maps.clone() };
	maps.iter().try_for_each(|m| check_map(m).map(|_| ()))?;
	let (w, h) = (a.width.clamp(16, 16384) as i32, if a.height == 0 { a.width } else { a.height }.clamp(16, 16384) as i32);
	if evaluated(s, o)?.uvs().is_none() {
		s.run("uv.smart_project", json!({ "objects": [name] }))?;
	}
	let m = evaluated(s, o)?;
	texels::uv_map(&m, &a.uv).with_context(|| format!("no UV map '{}'", a.uv))?;
	let ob = s.doc.objects.get(o).unwrap();
	let mat = match s.doc.material_in(ob, a.slot as usize) {
		Some(m) => m,
		None => {
			let k = s.doc.add(Material { name: a.name.clone(), ..Default::default() });
			let l = &mut s.doc.meshes.get_mut(id).unwrap().materials;
			if l.len() <= a.slot as usize {
				l.resize(a.slot as usize + 1, Id::NONE);
			}
			l[a.slot as usize] = k;
			k
		}
	};
	let title = s.doc.get(mat).unwrap().name.clone();
	if !s.doc.get(mat).unwrap().paint.is_empty() {
		bail!("'{title}' has paint layers already; paint.map_add and paint.resize change them");
	}
	// what it shows now
	let mut base: Vec<LayerMap> = maps.iter().map(|m| LayerMap { name: m.clone(), value: map_kind(m).unwrap().empty, ..Default::default() }).collect();
	set_mut(s, mat).clone_from(&PaintSet { width: w, height: h, uv: a.uv.clone(), margin: a.margin.min(64) as i32, ..Default::default() });
	if a.keep {
		let fields: Vec<Field> = maps.iter().map(|m| skin::channel(&s.doc, mat, m)).collect::<Result<_>>()?;
		let mut draws = Vec::new();
		for (i, f) in fields.iter().enumerate() {
			let color = map_kind(&maps[i]).unwrap().color;
			match f.fixed() {
				Some(_) if color => base[i].value = f.fixed_as::<Vec4>().unwrap_or(Vec4::ONE).xyz().extend(1.0),
				Some(_) => base[i].value = Vec4::splat(f.fixed_as::<f32>().unwrap_or(0.0)),
				None => draws.push((i, f.clone(), color)),
			}
		}
		if !draws.is_empty() {
			let (m, t, uv) = worn(s, o, mat)?;
			let l: Vec<(Field, bool)> = draws.iter().map(|d| (d.1.clone(), d.2)).collect();
			for (d, t) in draws.iter().zip(draw(&m, &t, &uv, &l)) {
				base[d.0].tiles = t;
			}
		}
	}
	let color = base.iter().find(|m| m.name == "base_color").map(|m| m.value);
	let mut list: Vec<SetMap> = maps.iter().map(|m| image_for(s, &title, m, w, h)).collect();
	if maps.iter().any(|m| m == "height") {
		list.push(image_for(s, &title, compose::NORMAL, w, h));
	}
	let (mut nodes, mut set) = (Map::new(), Map::new());
	list.iter().for_each(|m| wire(s, &mut nodes, &mut set, m, &a.uv));
	nodes.insert("Surface".into(), json!(["bsdf_principled", set]));
	nodes.insert("Out".into(), json!(["output_material", { "Surface": "@Surface" }]));
	let mut m = s.doc.get(mat).unwrap().clone();
	graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": nodes }), BuildOptions { clear: true, layout: true })?;
	if maps.iter().any(|m| m == "alpha") {
		m.alpha_mode = AlphaMode::Blend;
	}
	if let Some(c) = color {
		m.viewport_color = c;
	}
	m.paint.maps = list;
	m.paint.layers = vec![PaintLayer { name: "Base".into(), kind: LayerKind::Fill, maps: base, ..Default::default() }, PaintLayer { name: "Paint".into(), maps: maps.iter().map(|m| LayerMap { name: m.clone(), ..Default::default() }).collect(), ..Default::default() }];
	m.paint.active = "Paint".into();
	let images: Vec<Json> = m.paint.maps.iter().map(|x| json!({ "map": x.name, "image": s.doc.get(x.image).unwrap().name })).collect();
	*s.doc.get_mut(mat).unwrap() = m;
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "material": title, "width": w, "height": h, "images": images, "layers": self::list(&s.doc.get(mat).unwrap().paint) }))
}
fn values(a: &LayerAdd) -> Vec<(&'static str, Vec4)> {
	let n = Vec4::splat;
	let mut l = Vec::new();
	l.extend(a.color.map(|c| ("base_color", Vec4::from(c))));
	l.extend(a.metallic.map(|v| ("metallic", n(v))));
	l.extend(a.roughness.map(|v| ("roughness", n(v))));
	l.extend(a.height.map(|v| ("height", n(v))));
	l.extend(a.emission.map(|c| ("emission", Vec4::from(c))));
	l.extend(a.alpha.map(|v| ("alpha", n(v))));
	l
}
fn add(s: &mut Session, a: LayerAdd) -> Result<Json> {
	let mat = material(s, &a.material)?;
	let p = s.doc.get(mat).unwrap().paint.clone();
	let v = values(&a);
	// what a fill layer is given says which maps it changes
	let names: Vec<String> = if !a.maps.is_empty() {
		a.maps.clone()
	} else if a.kind == LayerKind::Fill && a.source.is_empty() && !(v.is_empty() && a.image.is_empty()) {
		let mut l: Vec<String> = v.iter().map(|x| x.0.to_string()).collect();
		if !a.image.is_empty() && !l.iter().any(|x| x == "base_color") {
			l.push("base_color".into());
		}
		l
	} else {
		p.maps.iter().map(|m| m.name.clone()).filter(|m| m != compose::NORMAL).collect()
	};
	for n in &names {
		check_map(n)?;
		if !p.maps.iter().any(|m| m.name == *n) {
			bail!("the material has no map '{n}'; add it with paint.map_add");
		}
	}
	if !a.group.is_empty() && !p.layers.iter().any(|l| l.kind == LayerKind::Group && l.name == a.group) {
		bail!("no group '{}'", a.group);
	}
	let mut l = PaintLayer { name: free_name(&p, if a.name.is_empty() { "Layer" } else { &a.name }), kind: a.kind, group: a.group.clone(), opacity: a.opacity.clamp(0.0, 1.0), blend: a.blend, scale: a.scale.max(1e-3), ..Default::default() };
	if a.kind != LayerKind::Group {
		l.maps = names.iter().map(|n| LayerMap { name: n.clone(), value: v.iter().find(|x| x.0 == n).map_or(map_kind(n).unwrap().empty, |x| x.1), ..Default::default() }).collect();
	}
	if !a.image.is_empty() {
		let i = s.doc.find::<Image>(&a.image).ok_or_else(|| anyhow!("no image '{}'", a.image))?;
		let to = if names.len() == 1 { names[0].as_str() } else { "base_color" };
		if let Some(m) = l.maps.iter_mut().find(|m| m.name == to) {
			m.image = i;
		}
	}
	if !a.source.is_empty() {
		if a.kind != LayerKind::Fill {
			bail!("only a fill layer takes a material");
		}
		l.material = s.doc.find::<Material>(&a.source).ok_or_else(|| anyhow!("no material '{}'", a.source))?;
	}
	let name = l.name.clone();
	let at = match if a.above.is_empty() { index(&p, "") } else { index(&p, &a.above) } {
		Ok(i) => i + 1,
		Err(e) if !a.above.is_empty() => return Err(e),
		Err(_) => p.layers.len(),
	};
	let from = l.material != Id::NONE;
	let p = set_mut(s, mat);
	p.layers.insert(at, l);
	p.active = name.clone();
	p.edit_mask = false;
	if from {
		fill_again(s, mat, &name)?;
	}
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "layer": name, "layers": list(&s.doc.get(mat).unwrap().paint) }))
}
/// Take the maps of a fill layer from its material once more.
fn fill_again(s: &mut Session, mat: Id<Material>, layer: &str) -> Result<()> {
	let o = s.active()?;
	let p = &s.doc.get(mat).unwrap().paint;
	let l = &p.layers[index(p, layer)?];
	if l.material == Id::NONE {
		return Ok(());
	}
	let maps: Vec<String> = l.maps.iter().map(|m| m.name.clone()).collect();
	let from = l.material;
	if from == mat {
		bail!("a layer cannot show the material it belongs to");
	}
	let f: Vec<(Field, bool)> = maps.iter().map(|m| Ok((skin::channel(&s.doc, from, m)?, map_kind(m).unwrap().color))).collect::<Result<_>>()?;
	let (m, t, uv) = worn(s, o, mat)?;
	let tiles = draw(&m, &t, &uv, &f);
	let p = set_mut(s, mat);
	let i = index(p, layer)?;
	p.layers[i].maps.iter_mut().zip(tiles).for_each(|(m, t)| m.tiles = t);
	Ok(())
}
fn change(s: &mut Session, a: Set) -> Result<Json> {
	let mat = material(s, &a.material)?;
	let image = match a.image.as_deref() {
		None => None,
		Some("") => Some(Id::NONE),
		Some(n) => Some(s.doc.find::<Image>(n).ok_or_else(|| anyhow!("no image '{n}'"))?),
	};
	let p = set_mut(s, mat);
	let i = index(p, &a.layer)?;
	if a.active == Some(true) || (a.active.is_none() && a.edit_mask.is_some()) {
		p.active = p.layers[i].name.clone();
	}
	if a.active == Some(true) {
		p.edit_mask = false;
	}
	if let Some(e) = a.edit_mask {
		p.edit_mask = e;
		p.layers[i].masked |= e;
	}
	if let Some(n) = &a.name {
		let old = p.layers[i].name.clone();
		if *n != old {
			let n = free_name(p, n);
			p.layers.iter_mut().filter(|l| l.group == old).for_each(|l| l.group = n.clone());
			if p.active == old {
				p.active = n.clone();
			}
			p.layers[i].name = n;
		}
	}
	if let Some(g) = &a.group {
		let own = p.layers[i].name.clone();
		// a group must not end up inside itself
		let mut up = g.clone();
		for _ in 0..64 {
			if up == own {
				bail!("a group cannot go into itself");
			}
			match p.layer(&up) {
				Some(l) => up = l.group.clone(),
				None => break,
			}
		}
		if !g.is_empty() && !p.layers.iter().any(|l| l.name == *g && l.kind == LayerKind::Group) {
			bail!("no group '{g}'");
		}
		p.layers[i].group = g.clone();
	}
	let l = &mut p.layers[i];
	l.visible = a.visible.unwrap_or(l.visible);
	l.blend = a.blend.unwrap_or(l.blend);
	l.scale = a.scale.unwrap_or(l.scale).max(1e-3);
	if a.map.is_empty() {
		if a.on.is_some() || a.value.is_some() || image.is_some() {
			bail!("`map` says which map to change");
		}
		l.opacity = a.opacity.unwrap_or(l.opacity).clamp(0.0, 1.0);
	} else {
		check_map(&a.map)?;
		if !l.maps.iter().any(|m| m.name == a.map) {
			l.maps.push(LayerMap { name: a.map.clone(), value: map_kind(&a.map).unwrap().empty, ..Default::default() });
		}
		let m = l.maps.iter_mut().find(|m| m.name == a.map).unwrap();
		m.on = a.on.unwrap_or(m.on);
		m.opacity = a.opacity.unwrap_or(m.opacity).clamp(0.0, 1.0);
		if let Some(v) = &a.value {
			m.value = match v[..] {
				[x] => Vec4::splat(x),
				[r, g, b] => Vec4::new(r, g, b, 1.0),
				[r, g, b, a] => Vec4::new(r, g, b, a),
				_ => bail!("`value` takes one number, or three or four for a colour"),
			};
			if l.kind == LayerKind::Fill {
				m.tiles = Tiles::default();
			}
		}
		if let Some(i) = image {
			m.image = i;
			if l.kind == LayerKind::Fill {
				m.tiles = Tiles::default();
			}
		}
	}
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "layers": list(&s.doc.get(mat).unwrap().paint) }))
}
fn mask(s: &mut Session, a: MaskArgs) -> Result<Json> {
	let mat = material(s, &a.material)?;
	let p = s.doc.get(mat).unwrap().paint.clone();
	let i = index(&p, &a.layer)?;
	let (cols, rows) = ((p.width as usize).div_ceil(SIDE), (p.height as usize).div_ceil(SIDE));
	let every = |f: &(dyn Fn(usize, usize) -> f32 + Sync)| Tiles((0..cols * rows).into_par_iter().map(|k| { let (cx, cy) = (k % cols, k / cols); (Tiles::key(cx as u32, cy as u32), Buf::from((0..AREA).map(|i| (f(cx * SIDE + i % SIDE, cy * SIDE + i / SIDE).clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect::<Vec<u8>>())) }).collect::<Vec<_>>().into_iter().collect());
	let mut l = p.layers[i].clone();
	l.masked = true;
	match a.op {
		MaskOp::White | MaskOp::Black => (l.mask, l.mask_value) = (Tiles::default(), if a.op == MaskOp::White { 1.0 } else { 0.0 }),
		MaskOp::Remove => (l.mask, l.mask_value, l.masked) = (Tiles::default(), 1.0, false),
		MaskOp::Invert => {
			l.mask_value = 1.0 - l.mask_value;
			l.mask.0.values_mut().for_each(|t| *t = t.iter().map(|x| 255 - x).collect());
		}
		MaskOp::Image => {
			let id = s.doc.find::<Image>(&a.image).ok_or_else(|| anyhow!("no image '{}'", a.image))?;
			let pic = s.doc.images.get(id).and_then(Picture::new).ok_or_else(|| anyhow!("the image '{}' has no pixels", a.image))?;
			let size = Vec2::new(p.width as f32, p.height as f32);
			l.mask = every(&|x, y| {
				let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / size;
				let c = pic.at(Vec2::new(q.x, 1.0 - q.y), Filter::Linear, Edge::Repeat);
				c.x * 0.2126 + c.y * 0.7152 + c.z * 0.0722
			});
		}
		MaskOp::Sculpt | MaskOp::Selected => {
			let o = s.active()?;
			let (m, t, _) = worn(s, o, mat)?;
			let name = if a.op == MaskOp::Sculpt { attr::MASK } else { attr::SEL_FACE };
			if !m.attrs.contains_key(name) {
				bail!(if a.op == MaskOp::Sculpt { "nothing is masked" } else { "no face is selected" });
			}
			l.mask = every(&|x, y| {
				if x >= t.w || y >= t.h || t.tri[x + y * t.w] == texels::NONE {
					return 0.0;
				}
				let k = t.tri[x + y * t.w];
				texels::attribute(&m, name, t.corners[k as usize], t.faces[k as usize], t.weights_at(k, x, y)).map_or(0.0, |v| v.x)
			});
		}
	}
	let p = set_mut(s, mat);
	p.edit_mask = l.masked && matches!(a.op, MaskOp::White | MaskOp::Black);
	p.active = l.name.clone();
	p.layers[i] = l;
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "layers": list(&s.doc.get(mat).unwrap().paint) }))
}
fn merge(s: &mut Session, a: MergeArgs) -> Result<Json> {
	let mat = material(s, &a.material)?;
	let p = s.doc.get(mat).unwrap().paint.clone();
	let which: Vec<usize> = match a.what {
		Merge::Visible => (0..p.layers.len()).filter(|i| p.layers[*i].visible).collect(),
		Merge::Down => {
			let i = index(&p, &a.layer)?;
			let l = &p.layers[i];
			let below = (0..i).rev().find(|k| p.layers[*k].group == l.group && p.layers[*k].kind != LayerKind::Group).context("there is no layer below")?;
			let mut w = vec![below, i];
			if l.kind == LayerKind::Group {
				w.splice(1..1, (0..p.layers.len()).filter(|k| p.layers[*k].group == l.name && *k != i));
			}
			w
		}
	};
	if which.is_empty() {
		bail!("no layer is visible");
	}
	let mut part = p.clone();
	if a.what == Merge::Down {
		// both lie in the same group, which takes no part in this
		let g = part.layers[which[0]].group.clone();
		part.layers.iter_mut().filter(|l| l.group == g).for_each(|l| l.group.clear());
	}
	let low = &p.layers[which[0]];
	let maps: Vec<LayerMap> = p.maps.iter().filter(|m| m.name != compose::NORMAL).map(|m| (m, compose::flatten(&s.doc, &part, &which, &m.name))).filter(|x| !x.1.0.is_empty()).map(|(m, t)| LayerMap { name: m.name.clone(), tiles: t, ..Default::default() }).collect();
	let new = PaintLayer { name: low.name.clone(), group: if a.what == Merge::Down { low.group.clone() } else { String::new() }, maps, ..Default::default() };
	let gone: Vec<String> = which.iter().map(|i| p.layers[*i].name.clone()).collect();
	let p = set_mut(s, mat);
	p.active = new.name.clone();
	let mut k = 0;
	p.layers.retain(|_| { k += 1; !which.contains(&(k - 1)) || k - 1 == which[0] });
	let at = p.layers.iter().position(|l| l.name == new.name).unwrap();
	p.layers[at] = new;
	p.layers.iter_mut().filter(|l| gone.contains(&l.group)).for_each(|l| l.group.clear());
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "layers": list(&s.doc.get(mat).unwrap().paint) }))
}
fn map_add(s: &mut Session, a: MapArgs) -> Result<Json> {
	let mat = material(s, &a.material)?;
	check_map(&a.map)?;
	let (title, p) = { let m = s.doc.get(mat).unwrap(); (m.name.clone(), m.paint.clone()) };
	if p.maps.iter().any(|m| m.name == a.map) {
		bail!("'{title}' has that map already");
	}
	let mut new = vec![image_for(s, &title, &a.map, p.width, p.height)];
	if a.map == "height" {
		new.push(image_for(s, &title, compose::NORMAL, p.width, p.height));
	}
	let (mut nodes, mut set) = (Map::new(), Map::new());
	new.iter().for_each(|m| wire(s, &mut nodes, &mut set, m, &p.uv));
	let mut m = s.doc.get(mat).unwrap().clone();
	nodes.remove("Paint UV").filter(|_| m.nodes.find("Paint UV").is_none()).map(|n| nodes.insert("Paint UV".into(), n));
	let to = m.nodes.nodes.iter().find(|n| n.kind == "bsdf_principled").map(|n| n.name.clone()).context("the material has no Principled surface to show the map")?;
	graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": nodes }), BuildOptions { clear: false, layout: true })?;
	graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": { to: { "set": set } } }), BuildOptions { clear: false, layout: false })?;
	m.paint.maps.extend(new);
	*s.doc.get_mut(mat).unwrap() = m;
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "maps": s.doc.get(mat).unwrap().paint.maps.iter().map(|m| m.name.clone()).collect::<Vec<_>>() }))
}
fn map_remove(s: &mut Session, a: MapArgs) -> Result<Json> {
	let mat = material(s, &a.material)?;
	let p = &s.doc.get(mat).unwrap().paint;
	let gone: Vec<SetMap> = p.maps.iter().filter(|m| m.name == a.map || (a.map == "height" && m.name == compose::NORMAL)).cloned().collect();
	if gone.is_empty() {
		bail!("the material has no map '{}'", a.map);
	}
	if gone.len() == p.maps.len() {
		bail!("this is the only map");
	}
	let m = s.doc.get_mut(mat).unwrap();
	m.paint.maps.retain(|x| !gone.contains(x));
	m.paint.layers.iter_mut().for_each(|l| l.maps.retain(|x| x.name != a.map));
	for g in &gone {
		for n in [format!("Paint {}", label(&g.name)), if g.name == compose::NORMAL { "Paint Bend".into() } else { String::new() }] {
			if let Some(id) = m.nodes.find(&n).map(|n| n.id) {
				m.nodes.remove(id);
			}
		}
	}
	let left = m.paint.maps.iter().map(|m| m.name.clone()).collect::<Vec<_>>();
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "maps": left }))
}
fn resize(s: &mut Session, a: Resize) -> Result<Json> {
	let mat = material(s, &a.material)?;
	let p = s.doc.get(mat).unwrap().paint.clone();
	let old = (p.width as usize, p.height as usize);
	let (w, h) = (a.width.clamp(16, 16384) as usize, if a.height == 0 { a.width } else { a.height }.clamp(16, 16384) as usize);
	let scale = Vec2::new(old.0 as f32 / w as f32, old.1 as f32 / h as f32);
	// smaller: the mean of what comes together, so that nothing is skipped
	let n = Vec2::new(scale.x.max(1.0).ceil(), scale.y.max(1.0).ceil()).as_uvec2();
	let again = |t: &Tiles, f: Format, empty: Vec4| -> Tiles {
		if t.0.is_empty() {
			return Tiles::default();
		}
		let src = super::pixels::Source::Tiles(t.clone(), empty);
		let at = |x: i64, y: i64| thick(src.at(f, x.clamp(0, old.0 as i64 - 1) as usize, y.clamp(0, old.1 as i64 - 1) as usize));
		let look = |q: Vec2| { let b = q - 0.5; let (i, d) = (b.floor(), b - b.floor()); let (x, y) = (i.x as i64, i.y as i64); at(x, y).lerp(at(x + 1, y), d.x).lerp(at(x, y + 1).lerp(at(x + 1, y + 1), d.x), d.y) };
		let (cols, rows) = (w.div_ceil(SIDE), h.div_ceil(SIDE));
		Tiles((0..cols * rows)
			.into_par_iter()
			.filter_map(|k| {
				let px: Vec<Vec4> = (0..AREA)
					.map(|i| {
						let (x, y) = ((k % cols * SIDE + i % SIDE) as f32, (k / cols * SIDE + i / SIDE) as f32);
						let sum: Vec4 = (0..n.x * n.y).map(|j| look(Vec2::new(x + ((j % n.x) as f32 + 0.5) / n.x as f32, y + ((j / n.x) as f32 + 0.5) / n.y as f32) * scale)).sum();
						thin(sum / (n.x * n.y) as f32)
					})
					.collect();
				px.iter().any(|p| *p != empty).then(|| (Tiles::key((k % cols) as u32, (k / cols) as u32), Buf::from(pack(f, &px))))
			})
			.collect::<Vec<_>>()
			.into_iter()
			.collect())
	};
	let mut new = p.clone();
	(new.width, new.height) = (w as i32, h as i32);
	for l in &mut new.layers {
		let v = l.mask_value;
		l.mask = again(&l.mask, Format::Mask, Vec4::new(v, v, v, 1.0));
		for m in &mut l.maps {
			m.tiles = again(&m.tiles, if map_kind(&m.name).is_some_and(|k| k.color) { Format::Color } else { Format::Number }, Vec4::ZERO);
		}
	}
	*set_mut(s, mat) = new;
	compose::refresh(&mut s.doc, mat);
	Ok(json!({ "width": w, "height": h }))
}

fn has_set(s: &Session) -> Result<(), String> {
	material(s, "").map(|_| ()).map_err(|e| e.to_string())
}
pub fn register(r: &mut Registry) {
	r.add::<Setup, _, _>("paint.setup", "Set Up Textures", "Make a material paintable: images for its maps, a Principled surface that shows them, and two layers, one with what the material showed before and an empty one for brushes. Heights are shown through a normal map made from them.", setup).menu("Paint").poll(crate::sculpt::on_mesh);
	r.add::<LayerAdd, _, _>("paint.layer_add", "Add Layer", "Add a layer above the active one: painted, filled with values, an image or a material, or a group.", add).menu("Paint/Layer").poll(has_set);
	r.add::<One, _, _>("paint.layer_remove", "Remove Layer", "Remove a layer; the layers of a group stay.", |s, a| {
		let mat = material(s, &a.material)?;
		let p = set_mut(s, mat);
		let i = index(p, &a.layer)?;
		let l = p.layers.remove(i);
		p.layers.iter_mut().filter(|k| k.group == l.name).for_each(|k| k.group = l.group.clone());
		p.active = p.layers.get(i.min(p.layers.len().max(1) - 1)).map(|l| l.name.clone()).unwrap_or_default();
		p.edit_mask = false;
		compose::refresh(&mut s.doc, mat);
		Ok(json!({ "layers": list(&s.doc.get(mat).unwrap().paint) }))
	}).menu("Paint/Layer").poll(has_set);
	r.add::<One, _, _>("paint.layer_duplicate", "Duplicate Layer", "A copy of a layer above it.", |s, a| {
		let mat = material(s, &a.material)?;
		let p = set_mut(s, mat);
		let i = index(p, &a.layer)?;
		let mut l = p.layers[i].clone();
		l.name = free_name(p, &l.name);
		p.active = l.name.clone();
		p.layers.insert(i + 1, l);
		compose::refresh(&mut s.doc, mat);
		Ok(json!({ "layers": list(&s.doc.get(mat).unwrap().paint) }))
	}).menu("Paint/Layer").poll(has_set);
	r.add::<Move, _, _>("paint.layer_move", "Move Layer", "Change the order of the layers.", |s, a| {
		let mat = material(s, &a.material)?;
		let p = set_mut(s, mat);
		let i = index(p, &a.layer)?;
		let above = if a.above.is_empty() { None } else { Some(p.layers[index(p, &a.above)?].name.clone()) };
		let l = p.layers.remove(i);
		let to = match above {
			Some(n) => p.layers.iter().position(|l| l.name == n).map_or(p.layers.len(), |k| k + 1),
			None => (i as i64 + a.by as i64).clamp(0, p.layers.len() as i64) as usize,
		};
		p.layers.insert(to, l);
		compose::refresh(&mut s.doc, mat);
		Ok(json!({ "layers": list(&s.doc.get(mat).unwrap().paint) }))
	}).menu("Paint/Layer").poll(has_set);
	r.add::<Set, _, _>("paint.layer_set", "Change Layer", "Choose, rename, show or hide a layer, change its opacity, blend mode, group and maps. Without anything it lists the layers from top to bottom.", change).poll(has_set);
	r.add::<MaskArgs, _, _>("paint.layer_mask", "Layer Mask", "Give a layer a mask, fill it from an image, the sculpt mask or the selection, invert or remove it.", mask).menu("Paint/Layer").poll(has_set);
	r.add::<MergeArgs, _, _>("paint.layer_merge", "Merge Layers", "Make one painted layer out of a layer and the one below, or out of all visible ones.", merge).menu("Paint/Layer").poll(has_set);
	r.add::<One, _, _>("paint.layer_refresh", "Refresh Fill Layer", "Take the maps of a fill layer from its material again, after the material or the mesh changed.", |s, a| {
		let mat = material(s, &a.material)?;
		let n = { let p = &s.doc.get(mat).unwrap().paint; p.layers[index(p, &a.layer)?].name.clone() };
		fill_again(s, mat, &n)?;
		set_mut(s, mat).made = None;
		compose::refresh(&mut s.doc, mat);
		Ok(json!({ "layer": n }))
	}).menu("Paint/Layer").poll(has_set);
	r.add::<MapArgs, _, _>("paint.map_add", "Add Map", "One more map that layers can change.", map_add).menu("Paint").poll(has_set);
	r.add::<MapArgs, _, _>("paint.map_remove", "Remove Map", "Remove a map from all layers and from the material.", map_remove).menu("Paint").poll(has_set);
	r.add::<Resize, _, _>("paint.resize", "Resize Textures", "Change the size of the layers and their images.", resize).menu("Paint").poll(has_set);
}
