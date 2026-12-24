//! Commands that paint.
use super::vertex::colors;
use super::{Painting, Settings, Stroke, Target, Work, pixels};
use crate::sculpt::masks;
use crate::stroke::{Rgba, decode, encode};
use anyhow::{Context, Result, anyhow, bail};
use glam::{Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::*;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Area {
	/// Pixels of about the same colour that hang together with the one at the point
	#[default]
	Alike,
	/// Everything
	All,
	/// The face at the point
	Face,
	/// The face set at the point
	FaceSet,
	/// All that hangs together with the face at the point
	Connected,
}
pub const AREAS: [(&str, &str); 5] = [("alike", "Same Color"), ("all", "Everything"), ("face", "Face"), ("face_set", "Face Set"), ("connected", "Connected")];
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Form {
	/// From one point to the other
	#[default]
	Linear,
	/// From the first point outwards, as far as the second one
	Radial,
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaletteOp {
	/// Show the colours
	#[default]
	List,
	Add,
	/// Take away the colour with the number `index`
	Remove,
	/// Replace all colours by `colors`
	Set,
	/// The `count` colours an image is made of
	FromImage,
	/// Delete the palette
	Delete,
}
params! {
	struct Fill {
		#[serde(flatten)]
		target: Target,
		#[serde(flatten)]
		tip: Settings,
		/// Where to begin
		point: Option<[f32; 3]>,
		area: Area,
		/// How far colours may differ, 0 to 1
		tolerance: f32 = 0.1,
		/// Go on by this many pixels under the soft edge of the line that encloses the area
		grow: u32,
		strength: f32 = 1.0,
	}
	struct Gradient {
		#[serde(flatten)]
		target: Target,
		#[serde(flatten)]
		tip: Settings,
		/// The brush has its full strength here
		from: [f32; 3],
		/// Here it has faded away, or has the colour `end`
		to: [f32; 3] = [0.0, 0.0, 1.0],
		form: Form,
		/// Colour at the second point; without it the gradient fades out
		end: Option<Rgba>,
		strength: f32 = 1.0,
	}
	struct Pick {
		#[serde(flatten)]
		target: Target,
		point: [f32; 3],
		/// Put the colour into this palette
		palette: String,
	}
	struct Palette {
		op: PaletteOp,
		name: String = "Palette".into(),
		/// #rrggbb, a name, or linear numbers
		color: Option<Rgba>,
		index: u32,
		colors: Vec<Rgba>,
		image: String,
		count: u32 = 8,
	}
	struct ColorsNew {
		/// Name of the object; empty = the active one
		object: String,
		name: String,
		/// Every corner of a face can have its own colour
		corners: bool,
		/// #rrggbb, a name, or linear numbers
		color: Rgba = Rgba([1.0; 4]),
	}
}

pub fn stroke(s: &mut Session, a: Stroke) -> Result<Json> {
	if a.way.points.is_empty() {
		bail!("a stroke needs `points`");
	}
	let mut p = Painting::new(s, &a.target, &a.tip, &a.way)?;
	for (i, q) in a.way.points.iter().enumerate() {
		p.feed(Vec3::from(*q), a.way.pressure.get(i).or(a.way.pressure.last()).copied().unwrap_or(1.0));
	}
	p.finish();
	if p.dabs == 0 {
		bail!("the stroke does not touch the surface");
	}
	p.write(&mut s.doc, true);
	Ok(json!({ "dabs": p.dabs, "radius": p.aim.r }))
}
fn inner(w: &Work, p: [f32; 3]) -> Vec3 {
	if w.flat { w.canvases[0].ground.flat(Vec2::new(p[0], p[1])) } else { p.into() }
}
fn fill(s: &mut Session, a: Fill) -> Result<Json> {
	let mut w = Work::open(s, &a.target, &a.tip)?;
	let k = a.strength.clamp(0.0, 1.0);
	let at = a.point.map(|p| inner(&w, p));
	if a.area == Area::All {
		w.canvases.iter_mut().for_each(|c| c.flood(|_, _| Some((k, None))));
		if let Some((_, v)) = &mut w.verts {
			v.flood(|_| Some((k, None)));
		}
	} else if a.area == Area::Alike {
		let p = at.context("`point` says where to begin")?;
		for c in &mut w.canvases {
			let Some(on) = c.alike(p, a.tolerance.max(0.0), a.grow.min(256)) else { continue };
			let cols = c.ground.cols();
			c.flood(|s, _| on[s.x / super::texels::SIDE + s.y / super::texels::SIDE * cols].as_ref().is_some_and(|t| t[s.k]).then_some((k, None)));
		}
		if let Some((_, v)) = &mut w.verts {
			let on = v.alike(p, a.tolerance.max(0.0)).context("nothing there")?;
			v.flood(|v| on[v as usize].then_some((k, None)));
		}
	} else {
		let sh = w.shape.clone().context("a flat picture has no faces")?;
		let hit = sh.nearest(at.context("`point` says where to begin")?, false).context("nothing there")?;
		let on: Vec<bool> = match a.area {
			Area::Face => (0..sh.faces() as u32).map(|f| f == hit.face).collect(),
			Area::FaceSet => (0..sh.faces() as u32).map(|f| sh.set_of(f) == sh.set_of(hit.face)).collect(),
			_ => {
				let mut seen = vec![false; sh.verts()];
				masks::flood(&sh, hit.vert, &mut seen, |_| true);
				(0..sh.faces() as u32).map(|f| seen[sh.face(f)[0] as usize]).collect()
			}
		};
		for c in &mut w.canvases {
			let super::canvas::Ground::Surface(t) = &c.ground else { continue };
			let t = t.clone();
			c.flood(|s, _| on[t.faces[s.tri as usize] as usize].then_some((k, None)));
		}
		if let Some((_, v)) = &mut w.verts {
			v.flood(|v| sh.rings.of(v).iter().any(|c| on[sh.face_of(*c) as usize]).then_some((k, None)));
		}
	}
	w.write(&mut s.doc, &a.tip, None, true);
	Ok(Json::Null)
}
fn gradient(s: &mut Session, a: Gradient) -> Result<Json> {
	let mut w = Work::open(s, &a.target, &a.tip)?;
	let (p, q) = (inner(&w, a.from), inner(&w, a.to));
	let d = q - p;
	if d.length_squared() <= 0.0 {
		bail!("the two points lie on each other");
	}
	let k = a.strength.clamp(0.0, 1.0);
	let start = a.tip.color.map_or(Vec4::ONE, Vec4::from);
	let ends = a.end.map(|e| (start, Vec4::from(e)));
	let at = |x: Vec3| match a.form {
		Form::Linear => ((x - p).dot(d) / d.length_squared()).clamp(0.0, 1.0),
		Form::Radial => ((x - p).length() / d.length()).min(1.0),
	};
	// mixed as light; the colour alpha of the brush is already in the channel
	let share = |x: Vec3, kept: bool| {
		let t = at(x);
		match ends {
			Some((a, b)) => {
				let c = a.lerp(b, t);
				let c = if kept { encode(c) } else { c };
				(k * if start.w > 0.0 { (c.w / start.w).min(1.0) } else { c.w }, Some(c.xyz()))
			}
			None => (k * (1.0 - t), None),
		}
	};
	w.canvases.iter_mut().for_each(|c| c.flood(|s, _| Some(share(s.p, true))));
	let sh = w.shape.clone();
	if let (Some((_, v)), Some(sh)) = (&mut w.verts, &sh) {
		v.flood(|i| Some(share(sh.pos[i as usize], false)));
	}
	w.write(&mut s.doc, &a.tip, None, true);
	Ok(Json::Null)
}
/// What is painted at a place: linear colours and numbers by map.
pub fn pick(s: &mut Session, t: &Target, point: [f32; 3]) -> Result<Json> {
	let set = Settings { brush: super::What::Erase, ..Default::default() };
	// a painted layer may be empty there: look at the images, which hold what one sees
	let mut t = t.clone();
	let w = Work::open(s, &t, &set)?;
	let p = inner(&w, point);
	if let Some((_, v)) = &w.verts {
		return Ok(json!({ "color": v.pick(p).context("nothing there")?.to_array() }));
	}
	if t.image.is_empty() && t.on != super::On::Image {
		let o = s.object(&t.object)?;
		let mats: Vec<Id<Material>> = (0..64).filter_map(|i| s.doc.material_in(s.doc.objects.get(o)?, i)).filter(|m| s.doc.materials.get(*m).is_some_and(|m| !m.paint.is_empty())).collect();
		if let Some(m) = mats.first() {
			let mut out = serde_json::Map::new();
			for x in s.doc.materials.get(*m).unwrap().paint.maps.clone().iter().filter(|x| map_kind(&x.name).is_some()) {
				t.image = s.doc.get(x.image).unwrap().name.clone();
				t.on = super::On::Image;
				let w = Work::open(s, &t, &set)?;
				let c = w.canvases.iter().find_map(|c| c.pick(p)).context("nothing there")?[0];
				let color = map_kind(&x.name).unwrap().color;
				out.insert(x.name.clone(), if color { json!(decode(c).to_array()) } else { json!(c.x) });
				if x.name == "base_color" {
					out.insert("color".into(), json!(decode(c).to_array()));
				}
			}
			return Ok(Json::Object(out));
		}
	}
	let c = w.canvases.iter().find_map(|c| Some((c.pick(p)?[0], c.channels[0].srgb))).context("nothing there")?;
	Ok(json!({ "color": if c.1 { decode(c.0) } else { c.0 }.to_array() }))
}
/// Key of the palettes among the properties of the scene.
const KEY: &str = "palettes";
pub fn palettes(doc: &Document) -> Vec<(String, Vec<Vec4>)> {
	match doc.active_scene().props.get(KEY) {
		Some(Value::Map(m)) => m.iter().map(|(k, v)| (k.clone(), if let Value::List(l) = v { l.iter().map(Value::vec4).collect() } else { Vec::new() })).collect(),
		_ => Vec::new(),
	}
}
fn palette(s: &mut Session, a: Palette) -> Result<Json> {
	let mut l = palettes(&s.doc);
	let i = l.iter().position(|p| p.0 == a.name);
	let mut c = i.map(|i| l[i].1.clone()).unwrap_or_default();
	match a.op {
		PaletteOp::List => return Ok(json!(l.iter().map(|(n, c)| (n.clone(), json!(c.iter().map(|c| c.to_array()).collect::<Vec<_>>()))).collect::<serde_json::Map<_, _>>())),
		PaletteOp::Add => {
			let x = Vec4::from(a.color.context("`color` is missing")?);
			if !c.iter().any(|y| y.abs_diff_eq(x, 2e-3)) {
				c.push(x);
			}
		}
		PaletteOp::Remove => {
			if a.index as usize >= c.len() {
				bail!("the palette '{}' has {} colours", a.name, c.len());
			}
			c.remove(a.index as usize);
		}
		PaletteOp::Set => c = a.colors.iter().map(|c| Vec4::from(*c)).collect(),
		PaletteOp::FromImage => {
			let id = s.doc.find::<Image>(&a.image).ok_or_else(|| anyhow!("no image '{}'", a.image))?;
			c = main_colors(s.doc.get(id).unwrap(), a.count.clamp(1, 64) as usize)?;
		}
		PaletteOp::Delete => {}
	}
	l.retain(|p| p.0 != a.name);
	let out = json!(c.iter().map(|c| c.to_array()).collect::<Vec<_>>());
	if a.op != PaletteOp::Delete {
		l.push((a.name.clone(), c));
	}
	let m = l.into_iter().map(|(n, c)| (n, Value::List(c.into_iter().map(Value::Vec4).collect()))).collect();
	s.doc.active_scene_mut().props.insert(KEY.into(), Value::Map(m));
	Ok(json!({ "palette": a.name, "colors": out }))
}
/// The colours a picture is made of: groups of like pixels (Lloyd 1982), largest first.
pub fn main_colors(i: &Image, n: usize) -> Result<Vec<Vec4>> {
	let (src, f) = pixels::Source::picture(i).ok_or_else(|| anyhow!("the image '{}' has no pixels", i.name))?;
	let (w, h) = (i.width as usize, i.height as usize);
	let step = ((w * h) as f64 / 40_000.0).sqrt().max(1.0) as usize;
	let srgb = i.color_space == ColorSpace::Srgb && f == pixels::Format::Color;
	let px: Vec<Vec3> = (0..h).step_by(step).flat_map(|y| (0..w).step_by(step).map(move |x| (x, y))).map(|(x, y)| src.at(f, x, y)).filter(|c| c.w > 0.5).map(|c| if srgb { c } else { encode(c) }.xyz()).collect();
	let Some(first) = px.first() else { bail!("the image is transparent") };
	// begin with colours that lie far from each other
	let mut mid = vec![*first];
	while mid.len() < n {
		let far = px.iter().map(|p| (mid.iter().map(|m| m.distance_squared(*p)).fold(f32::MAX, f32::min), p)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
		if far.0 < 1e-5 {
			break;
		}
		mid.push(*far.1);
	}
	let mut size = vec![0; mid.len()];
	for _ in 0..12 {
		let near: Vec<usize> = px.par_iter().map(|p| (0..mid.len()).min_by(|a, b| mid[*a].distance_squared(*p).total_cmp(&mid[*b].distance_squared(*p))).unwrap()).collect();
		let mut sum = vec![(Vec3::ZERO, 0); mid.len()];
		px.iter().zip(&near).for_each(|(p, k)| sum[*k] = (sum[*k].0 + *p, sum[*k].1 + 1));
		sum.iter().enumerate().filter(|s| s.1.1 > 0).for_each(|(k, s)| mid[k] = s.0 / s.1 as f32);
		size = sum.iter().map(|s| s.1).collect();
	}
	let mut l: Vec<(usize, Vec3)> = size.into_iter().zip(mid).filter(|x| x.0 > 0).collect();
	l.sort_by_key(|x| std::cmp::Reverse(x.0));
	Ok(l.into_iter().map(|x| decode(x.1.extend(1.0))).collect())
}
fn colors_new(s: &mut Session, a: ColorsNew) -> Result<Json> {
	let o = s.object(&a.object)?;
	let id = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).context("only a mesh has vertex colours")?;
	let m = s.doc.meshes.get_mut(id).unwrap();
	let name = r3d_core::rename::unique(if a.name.is_empty() { attr::COLOR } else { &a.name }, |n| m.attrs.contains_key(n));
	let d = if a.corners { Domain::Corner } else { Domain::Vertex };
	let n = m.domain_len(d);
	m.set_attr(&name, d, AttrData::Vec4(vec![Vec4::from(a.color); n].into()));
	m.active_color = name.clone();
	Ok(json!({ "colors": name, "count": colors(m, &name).1.len() }))
}

pub fn register(r: &mut Registry) {
	super::layers::register(r);
	r.add::<Stroke, _, _>("paint.stroke", "Paint Stroke", "Draw a paint brush along points: on vertex colours, on an image or on the active layer of the material, on several maps at once. On a surface the points lie in the space of the object; with `flat` they are pixels of the picture.", stroke);
	r.add::<Fill, _, _>("paint.fill", "Fill", "Fill an area with colour: pixels like the one at a point, a face, a face set, or everything.", fill).menu("Paint");
	r.add::<Gradient, _, _>("paint.gradient", "Gradient", "Paint a gradient from one point to another over the whole surface or picture.", gradient).menu("Paint");
	r.add::<Pick, _, _>("paint.pick", "Pick Color", "The colour, roughness and so on at a place.", |s, a| {
		let r = pick(s, &a.target, a.point)?;
		if !a.palette.is_empty() && let Some(c) = r.get("color") {
			s.run("paint.palette", json!({ "op": "add", "name": a.palette, "color": c }))?;
		}
		Ok(r)
	});
	r.add::<Palette, _, _>("paint.palette", "Palette", "Colours to choose from, kept with the scene: list, add, remove, replace, or take them from an image.", palette);
	r.add::<ColorsNew, _, _>("paint.colors_add", "Add Vertex Colors", "Add colours to the vertices or corners of a mesh and paint on them from now on.", colors_new).menu("Paint");
}
