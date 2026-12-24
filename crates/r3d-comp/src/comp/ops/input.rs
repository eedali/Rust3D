//! Where pictures come from: given ones, files, films, the shape of a lens. And the nodes a graph ends in.
use super::super::card::{Fmt, Tex};
use super::super::kinds::{self, Kind, PLATE, passes_with, plain};
use super::super::nodes::{EDGES, SAMPLING, image, num, out, pick, space_prop};
use super::super::run::{Exec, hash_all};
use super::super::{Data, Inputs, hash_path};
use super::exr::{self, Layer};
use super::onto;
use crate::reel::{is_film, numbered};
use anyhow::{Context, Result, bail};
use glam::{DMat3, DVec2, Mat3};
use parking_lot::Mutex;
use r3d_core::defs::{self, Def, DefKind, PropDef, SocketDef as S, SocketKind as K};
use r3d_core::{ColorSpace, DataKind, Document, Id, Image, ImageSource, Node, NodeTree, Pixels, TreeKind, Value};
use r3d_nodes::graph::{self, Sockets};
use r3d_render::color;
use rustc_hash::FxHasher;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::Arc;

fn plate(x: &mut Exec, op: usize) -> Result<()> {
	let name = x.ops[op].ps("name");
	let p = x.i.plates.get(&name).with_context(|| format!("no picture '{name}'"))?;
	let f = match p.kind() {
		K::Float => Fmt::Num,
		K::Color => Fmt::Color,
		_ => Fmt::Full,
	};
	let (buf, scale) = match &p.data {
		Data::Buffer(b, s) => (b.clone(), *s),
		Data::Floats(v) => {
			let want = p.width as usize * p.height as usize * p.stride as usize;
			if v.len() < want {
				bail!("picture '{name}' is too short");
			}
			let g = x.gpu().clone();
			(g.checked("compositor input", || g.storage("comp plate", &v[..want]))?, 1.0)
		}
	};
	let t = x.canvas(f)?;
	x.run_with("cw_plate", &[p.width as f32, p.height as f32, p.channels as f32, scale, p.stride as f32, p.first as f32], &[], &[&buf], &[&t], None)?;
	x.set(op, "Out", t);
	Ok(())
}

// ---- files
/// Which picture of a film or of numbered files belongs to a frame.
fn frame_of(n: &dyn Fn(&str) -> Value, frame: f64, count: i32) -> Option<i32> {
	let (start, offset) = (n("start").as_i64().unwrap_or(1), n("offset").as_i64().unwrap_or(0));
	let count = match n("frames").as_i64().unwrap_or(0) {
		0 => count.max(1) as i64,
		c => c,
	};
	let k = frame.floor() as i64 - start;
	Some(match n("beyond").as_str() {
		Some("cycle") => k.rem_euclid(count) + offset,
		Some("nothing") if k < 0 || k >= count => return None,
		_ => k.clamp(0, count - 1) + offset,
	} as i32)
}
type Film = (PathBuf, r3d_video::Reader);
/// The films that are open; reading on is much faster than looking for a place.
static FILMS: Mutex<Vec<Film>> = Mutex::new(Vec::new());
fn with_film<R>(p: &std::path::Path, f: impl FnOnce(&mut r3d_video::Reader) -> Result<R>) -> Result<R> {
	let mut l = FILMS.lock();
	let i = match l.iter().position(|x| x.0 == p) {
		Some(i) => i,
		None => {
			l.truncate(3);
			l.insert(0, (p.into(), r3d_video::Reader::open(p)?));
			0
		}
	};
	f(&mut l[i].1)
}

enum What {
	/// pixels in the document
	Own(Id<Image>),
	File(PathBuf),
	Film(PathBuf, i32),
	Nothing,
}
/// The picture an Image node means at this frame, and how its numbers are written.
fn what(n: &Node, i: &Inputs) -> Result<(What, String, bool)> {
	let d = graph::def_of("image")?;
	let g = |k: &str| d.get(&n.params, k);
	let space = g("color_space").as_str().unwrap_or("auto").to_string();
	let file = g("file").as_str().unwrap_or_default().to_string();
	let of_file = |p: &str, seq: bool, count: i32| -> Result<What> {
		let path = i.path(p);
		if is_film(&path) {
			let count = if count > 1 { count } else { with_film(&path, |r| Ok((r.info.duration * r.info.fps).round() as i32)).unwrap_or(1) };
			return Ok(frame_of(&g, i.frame, count).map_or(What::Nothing, |k| What::Film(path, k)));
		}
		if seq {
			let count = if count > 1 { count } else { (0..100000).step_by(1).take_while(|k| *k == 0 || numbered(&path, *k).exists()).count() as i32 };
			return Ok(frame_of(&g, i.frame, count).map_or(What::Nothing, |k| What::File(numbered(&path, k))));
		}
		Ok(What::File(path))
	};
	if !file.is_empty() {
		return Ok((of_file(&file, g("sequence").as_bool() == Some(true), 0)?, space, false));
	}
	let id = g("image").as_ref().and_then(|r| r.id::<Image>()).unwrap_or(Id::NONE);
	let Some(im) = i.doc.images.get(id) else { return Ok((What::Nothing, space, false)) };
	let own = match im.color_space {
		ColorSpace::Srgb => "srgb",
		ColorSpace::Linear | ColorSpace::Data => "linear",
		ColorSpace::Acescg => "acescg",
	};
	let space = if space == "auto" { own.to_string() } else { space };
	Ok((
		match im.source {
			ImageSource::Movie | ImageSource::Sequence => of_file(&im.path, im.source == ImageSource::Sequence, im.frame_count)?,
			_ if im.pixels == Pixels::None && !im.path.is_empty() => What::File(i.path(&im.path)),
			_ => What::Own(id),
		},
		space,
		im.premultiplied,
	))
}

enum Px {
	Bytes(Vec<u8>),
	Floats(Arc<Vec<f32>>),
}
/// Pixels as light on the card, in their own size.
fn source(x: &mut Exec, n: &Node, layer: &str) -> Result<Option<Arc<Tex>>> {
	let (w, space, premul) = what(n, x.i)?;
	let (w, h, px, float, premul) = match w {
		What::Nothing => return Ok(None),
		What::Own(id) => {
			let im = x.i.doc.images.get(id).unwrap();
			let (w, h) = (im.width.max(0) as usize, im.height.max(0) as usize);
			match &im.pixels {
				Pixels::U8(b) if b.len() >= w * h * 4 => (w, h, Px::Bytes(b.to_vec()), false, premul),
				Pixels::F32(b) if b.len() >= w * h * 4 => (w, h, Px::Floats(Arc::new(b.to_vec())), true, premul),
				_ => {
					let c = im.generated_color.to_array();
					(1, 1, Px::Floats(Arc::new(c.to_vec())), true, false)
				}
			}
		}
		What::Film(p, k) => with_film(&p, |r| {
			let t = k as f64 / r.info.fps.max(1.0);
			let (_, rgb) = r.at(t)?.with_context(|| format!("{} has no picture {k}", p.display()))?;
			Ok((r.info.width, r.info.height, Px::Bytes(rgb.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect()), false, false))
		})?,
		What::File(p) if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exr")) => {
			let l = exr::layers(&p)?;
			let l = find(&l, layer).with_context(|| format!("{} has no layer '{layer}'", p.display()))?;
			let n = l.channels.len();
			let v = if n == 4 { l.data.clone() } else { Arc::new(l.data.chunks_exact(n).flat_map(|c| if n == 1 { [c[0], c[0], c[0], 1.0] } else { [c[0], c[1], c.get(2).copied().unwrap_or(0.0), 1.0] }).collect()) };
			(l.width, l.height, Px::Floats(v), true, true)
		}
		What::File(p) => match r3d_nodes::commands::load_pixels(&p)? {
			(w, h, Pixels::U8(b)) => (w as usize, h as usize, Px::Bytes(b.to_vec()), false, false),
			(w, h, Pixels::F32(b)) => (w as usize, h as usize, Px::Floats(Arc::new(b.to_vec())), true, false),
			_ => bail!("{} holds no picture", p.display()),
		},
	};
	let sp = match space.as_str() {
		"auto" => if float { "linear" } else { "srgb" },
		s => s,
	};
	let sp = color::space(sp).with_context(|| format!("no colour space '{sp}'"))?;
	let gpu = x.gpu().clone();
	let limit = gpu.device.limits().max_texture_dimension_2d as usize;
	if w == 0 || h == 0 || w > limit || h > limit {
		bail!("a picture of {w} x {h} pixels does not fit on the card");
	}
	let raw = gpu.checked("compositor file", || {
		let (f, b): (_, &[u8]) = match &px {
			Px::Bytes(b) => (wgpu::TextureFormat::Rgba8Unorm, &b[..w * h * 4]),
			Px::Floats(v) => (wgpu::TextureFormat::Rgba32Float, bytemuck::cast_slice(&v[..w * h * 4])),
		};
		gpu.texture("comp file", w as u32, h as u32, f, wgpu::TextureUsages::TEXTURE_BINDING, Some(b))
	})?;
	let raw = super::super::card::lone(raw);
	let t = x.tex(w as u32, h as u32, Fmt::Color)?;
	let mut nums = vec![sp.curve as u32 as f32, premul as u32 as f32];
	let m = if sp.gamut == color::Gamut::Rec709 { Mat3::IDENTITY } else { color::narrow(color::matrix(sp.gamut, color::Gamut::Rec709)) };
	nums.extend(m.to_cols_array());
	x.run("cw_decode", &nums, &[&raw], &[&t])?;
	Ok(Some(t))
}
/// A layer by its name, the picture itself for an empty one.
fn find<'a>(l: &'a [Layer], name: &str) -> Option<&'a Layer> {
	if name.is_empty() {
		return ["", "Combined", "Image", "Composite"].iter().find_map(|n| l.iter().find(|l| l.name == *n || l.name.ends_with(&format!(".{n}")) && !n.is_empty())).or_else(|| l.iter().find(|l| l.color())).or(l.first());
	}
	l.iter().find(|l| l.name == name).or_else(|| l.iter().find(|l| l.name.ends_with(&format!(".{name}"))))
}
/// The matrix that lays a picture of `w` by `h` pixels on the canvas.
pub(super) fn fit(x: &Exec, how: &str, w: u32, h: u32) -> DMat3 {
	let r = x.i.rect.map(|v| v as f64);
	let (w, h) = (w as f64, h as f64);
	let (sx, sy) = (r[2] / w, r[3] / h);
	let s = match how {
		"fill" => DVec2::splat(sx.max(sy)),
		"stretch" => DVec2::new(sx, sy),
		"pixels" => DVec2::splat(r[2] / x.i.full.0.max(1) as f64),
		_ => DVec2::splat(sx.min(sy)),
	};
	DMat3::from_translation(DVec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5)) * DMat3::from_scale(s) * DMat3::from_translation(DVec2::new(-w * 0.5, -h * 0.5))
}
/// Lay a picture on the canvas by a matrix from its pixels to those of the canvas.
pub(super) fn lay(x: &mut Exec, t: &Arc<Tex>, m: DMat3, edge: u32, how: u32) -> Result<Arc<Tex>> {
	if m.determinant().abs() < 1e-12 {
		return onto(x, "cw_fill", &[0.0; 4], &[], Fmt::Color);
	}
	// it lies there already
	if (t.w, t.h) == x.i.size && m.abs_diff_eq(DMat3::IDENTITY, 1e-6) {
		return Ok(t.clone());
	}
	let b = m.inverse();
	let n = [b.x_axis.x, b.y_axis.x, b.z_axis.x, b.x_axis.y, b.y_axis.y, b.z_axis.y].map(|v| v as f32);
	onto(x, "cw_place", &[n[0], n[1], n[2], n[3], n[4], n[5], edge as f32, how as f32], &[t], Fmt::Color)
}
/// Pixels of an Image node in their own size, and how the node lays them.
pub(super) fn pixels(x: &mut Exec, op: usize, layer: &str) -> Result<Option<(Arc<Tex>, String)>> {
	let how = x.ops[op].ps("fit");
	let node = x.ops[op].node.clone();
	let mut h = FxHasher::default();
	outside(&node, x.i, &mut h);
	let key = hash_all(&(std::hash::Hasher::finish(&h), layer, x.i.precise, x.ops[op].ps("color_space"), "source"));
	let mut none = false;
	let t = x.kept(key, |x| {
		Ok(match source(x, &node, layer)? {
			Some(t) => t,
			None => {
				none = true;
				let t = x.tex(1, 1, Fmt::Color)?;
				x.run("cw_fill", &[0.0; 4], &[], &[&t])?;
				t
			}
		})
	})?;
	Ok((!none).then_some((t, how)))
}
/// Every picture a file holds beside the first, by socket name.
pub fn file_layers(n: &Node, doc: &Document) -> Vec<(String, K)> {
	let d = defs::def(DefKind::Node, "image");
	let get = |k: &str| d.as_ref().map(|d| d.get(&n.params, k)).unwrap_or_default();
	let mut p = get("file").as_str().unwrap_or_default().to_string();
	if p.is_empty() {
		p = get("image").as_ref().and_then(|r| r.id::<Image>()).and_then(|i| doc.images.get(i)).map(|i| i.path.clone()).unwrap_or_default();
	}
	if !p.to_lowercase().ends_with(".exr") {
		return Vec::new();
	}
	let root = graph::ROOT.read().clone();
	let path = match (p.strip_prefix("//"), root) {
		(Some(p), Some(r)) => r.join(p),
		(Some(p), None) => p.into(),
		_ => PathBuf::from(&p),
	};
	let Ok(l) = exr::layers(&path) else { return Vec::new() };
	if l.len() < 2 {
		return Vec::new();
	}
	l.iter()
		.filter(|l| !l.name.is_empty())
		.map(|l| (l.name.clone(), if l.channels.len() == 1 { K::Float } else if l.color() { K::Color } else { K::Vector }))
		.collect()
}

fn picture(x: &mut Exec, op: usize) -> Result<()> {
	let sockets: Vec<(String, K)> = x.ops[op].socks.outputs.iter().map(|o| (o.name.clone(), o.kind)).collect();
	let (edge, how) = (pick(&EDGES, &x.ops[op].ps("edges")), sampling(x, op));
	for (name, kind) in sockets {
		if name == "Alpha" {
			continue;
		}
		let layer = if name == "Image" { x.ops[op].ps("layer") } else { name.clone() };
		if name != "Image" && !x.wanted(op, &name) {
			continue;
		}
		let t = match pixels(x, op, &layer)? {
			Some((t, fitting)) if t.w * t.h > 1 => {
				let m = fit(x, &fitting, t.w, t.h);
				lay(x, &t, m, edge, how)?
			}
			Some((t, _)) => t,
			None => {
				if x.ops[op].ps("file").is_empty() && !x.ops[op].node.params.contains_key("image") {
					x.note(op, "no picture is chosen");
				}
				onto(x, "cw_fill", &[0.0; 4], &[], Fmt::Color)?
			}
		};
		if name == "Image" {
			let a = super::like(x, "cw_opaque", &[], &[&t], Fmt::Num)?;
			x.set(op, "Alpha", a);
		}
		let t = if kind == K::Float { super::like(x, "cw_first", &[], &[&t], Fmt::Num)? } else { t };
		x.set(op, &name, t);
	}
	Ok(())
}
pub(super) fn sampling(x: &Exec, op: usize) -> u32 {
	match x.ops[op].ps("interpolation").as_str() {
		"nearest" => 0,
		"bicubic" => 2,
		_ => 1,
	}
}
/// A number for some pixels that no others ever get: where they lie may belong to others as soon as they are gone.
fn stamp(p: &Pixels) -> u64 {
	static SEEN: Mutex<(u64, Vec<(Pixels, u64)>)> = Mutex::new((0, Vec::new()));
	let mut l = SEEN.lock();
	// what nobody else holds any more is let go
	l.1.retain_mut(|s| match &mut s.0 {
		Pixels::U8(b) => b.own().is_none(),
		Pixels::F32(b) => b.own().is_none(),
		Pixels::None => false,
	});
	let same = |q: &Pixels| match (p, q) {
		(Pixels::U8(a), Pixels::U8(b)) => a.same(b),
		(Pixels::F32(a), Pixels::F32(b)) => a.same(b),
		_ => false,
	};
	if let Some(s) = l.1.iter().find(|s| same(&s.0)) {
		return s.1;
	}
	l.0 += 1;
	let n = l.0;
	l.1.push((p.clone(), n));
	n
}
fn outside(n: &Node, i: &Inputs, h: &mut FxHasher) {
	match what(n, i) {
		Ok((What::Own(id), s, p)) => {
			let im = i.doc.images.get(id).unwrap();
			(s, p, im.width, im.height).hash(h);
			match &im.pixels {
				Pixels::None => super::super::flat::hash_of(&im.generated_color, h),
				p => stamp(p).hash(h),
			}
		}
		Ok((What::File(p), s, a)) => {
			(s, a).hash(h);
			hash_path(&p, h);
		}
		Ok((What::Film(p, k), s, a)) => {
			(s, a, k).hash(h);
			hash_path(&p, h);
		}
		Ok((What::Nothing, ..)) => 7u8.hash(h),
		Err(_) => 9u8.hash(h),
	}
}

// ---- the opening of a lens
/// Blades, turn, roundness, covered middle, spread of the colours.
pub(super) fn blades(x: &mut Exec, op: usize) -> Result<[f32; 5]> {
	Ok([x.num(op, "Flaps")?.clamp(3.0, 24.0).round(), x.num(op, "Angle")?, x.num(op, "Roundness")?.clamp(0.0, 1.0), x.num(op, "Catadioptric Size")?.clamp(0.0, 0.99), x.num(op, "Color Shift")?.clamp(-1.0, 1.0)])
}
fn bokeh_image(x: &mut Exec, op: usize) -> Result<()> {
	let [a, b, c, d, e] = blades(x, op)?;
	let size = x.ops[op].pf("size");
	let r = size * 0.5 * x.i.rect[2] / x.i.full.0.max(1) as f32;
	let t = onto(x, "cw_bokeh", &[a, b, c, d, e, r], &[], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}

/// Sockets of a Render Layers node: the picture, then every pass that is made, asked for or in use.
fn render_layers(doc: &Document, tree: &NodeTree, n: &Node) -> Sockets {
	let mut o = vec![out("Image"), num("Alpha"), out("Noisy Image").desc("As it came from the samples")];
	let all = n.params.get("show").and_then(Value::as_str) == Some("all");
	let scene = n.params.get("scene").and_then(Value::as_ref).and_then(|r| r.id::<r3d_core::Scene>()).unwrap_or(doc.scene);
	let on: Vec<String> = doc.scenes.get(scene).map(|s| s.render.passes.iter().flat_map(|w| w.split([' ', ','])).map(|w| w.trim().to_lowercase()).collect()).unwrap_or_default();
	for (word, name, kind) in PASSES {
		let used = tree.links.iter().any(|l| l.from == n.id && l.from_socket == *name);
		if all || used || on.iter().any(|w| w == word) {
			o.push(S::plain(name, *kind));
		}
	}
	// own pictures of materials and light groups, by their names
	for a in doc.scenes.get(scene).map(super::super::own_passes).unwrap_or_default() {
		if !o.iter().any(|x| x.name == a.0) {
			o.push(S::plain(&a.0, a.1));
		}
	}
	Sockets { inputs: Vec::new(), outputs: o }
}
/// The word in `scene/render/passes`, the name of the picture and what it holds.
pub const PASSES: &[(&str, &str, K)] = &[
	("depth", "Depth", K::Float),
	("mist", "Mist", K::Float),
	("position", "Position", K::Vector),
	("normal", "Normal", K::Vector),
	("motion", "Vector", K::Vector),
	("uv", "UV", K::Vector),
	("albedo", "Albedo", K::Color),
	("object_index", "Object Index", K::Float),
	("material_index", "Material Index", K::Float),
	("ao", "AO", K::Color),
	("diffuse", "Diffuse Direct", K::Color),
	("diffuse", "Diffuse Indirect", K::Color),
	("diffuse", "Diffuse Color", K::Color),
	("glossy", "Glossy Direct", K::Color),
	("glossy", "Glossy Indirect", K::Color),
	("glossy", "Glossy Color", K::Color),
	("transmission", "Transmission Direct", K::Color),
	("transmission", "Transmission Indirect", K::Color),
	("transmission", "Transmission Color", K::Color),
	("volume", "Volume Direct", K::Color),
	("volume", "Volume Indirect", K::Color),
	("emission", "Emission", K::Color),
	("environment", "Environment", K::Color),
	("shadow_catcher", "Shadow Catcher", K::Color),
];
/// Names of the sockets of a File Output node.
pub fn slots(n: &Node) -> Vec<(String, K)> {
	let Some(Value::List(l)) = n.params.get("slots") else { return vec![("Image".into(), K::Color)] };
	let l: Vec<(String, K)> = l
		.iter()
		.filter_map(|v| match v {
			Value::Str(s) => Some((s.clone(), K::Color)),
			Value::List(p) => Some((p.first()?.as_str()?.to_string(), p.get(1).and_then(Value::as_str).and_then(K::from_name).unwrap_or(K::Color))),
			_ => None,
		})
		.collect();
	if l.is_empty() { vec![("Image".into(), K::Color)] } else { l }
}

pub(super) fn register() {
	passes_with(Def::new(PLATE, "Picture", "internal").props([PropDef::new("name", ""), PropDef::new("key", 0i64)]).trees(&[TreeKind::Texture]), Kind::default(), plate);
	let mut space = space_prop("color_space", "linear");
	space.options.insert(0, ("auto".into(), "By the file".into()));
	space.default = "auto".into();
	passes_with(
		Def::new("image", "Image", "input")
			.desc("A picture, numbered pictures or a film. EXR files give every layer they hold")
			.props([
				PropDef::reference("image", DataKind::Image),
				PropDef::new("file", "").desc("A file instead of a picture of the project; // is next to the project"),
				PropDef::new("layer", "").desc("The layer of an EXR file that is the picture"),
				PropDef { options: [("fit", "Fit"), ("fill", "Fill"), ("stretch", "Stretch"), ("pixels", "Pixel by pixel")].map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..PropDef::new("fit", "fit") }.desc("How it lies in the frame"),
				space,
				PropDef::choice("interpolation", &SAMPLING),
				PropDef::choice("edges", &EDGES),
				PropDef::new("sequence", false).desc("The file is the first of numbered ones"),
				PropDef::new("start", 1i64).desc("Frame at which it begins"),
				PropDef::new("offset", 0i64).desc("Pictures left out at the beginning"),
				PropDef::new("frames", 0i64).min(0.0).desc("How many pictures, 0 = all"),
				PropDef::choice("beyond", &["hold", "cycle", "nothing"]).desc("What is seen before and after"),
			])
			.outputs([out("Image"), num("Alpha")]),
		Kind { outside: Some(outside), ..Default::default() },
		picture,
	);
	graph::register_dynamic("image", |doc, _, n| {
		let mut o = vec![out("Image"), num("Alpha")];
		o.extend(file_layers(n, doc).into_iter().filter(|l| l.0 != "Image" && l.0 != "Alpha").map(|(n, k)| S::plain(&n, k)));
		Sockets { inputs: Vec::new(), outputs: o }
	});
	kinds::passes(
		Def::new("bokeh_image", "Bokeh Image", "input").desc("The opening of a lens, for Bokeh Blur").props([PropDef::new("size", 0.0).min(0.0).desc("Width of the picture in pixels, 0 = as high as the frame")]).inputs([S::int("Flaps", 6).range(3.0, 24.0), S::float("Angle", 0.0), S::factor("Roundness", 0.0), S::factor("Catadioptric Size", 0.0).desc("Share of the middle that a mirror covers"), S::float("Color Shift", 0.0).range(-1.0, 1.0)]).outputs([out("Image")]),
		bokeh_image,
	);
	plain(Def::new("render_layers", "Render Layers", "input").desc("The render and its passes; a pass that is used is made").props([PropDef::reference("scene", DataKind::Scene), PropDef::choice("show", &["all", "used"]).desc("Sockets of the passes that are made or used, or of all")]));
	graph::register_dynamic("render_layers", render_layers);
	if defs::def(DefKind::Node, "scene_time").is_none() {
		plain(Def::new("scene_time", "Scene Time", "scene").outputs([S::float("Seconds", 0.0), S::float("Frame", 0.0)]));
	}
	plain(Def::new("time_curve", "Time Curve", "input").desc("0 to 1 between two frames, by a curve").props([PropDef::new("start", 1i64), PropDef::new("end", 250i64), PropDef::new("curve", Value::List([[0.0, 0.0], [1.0, 1.0]].map(|p| Value::List(p.map(Value::Float).to_vec())).to_vec())).desc("Points: [[x, y], ...]")]).outputs([S::float("Fac", 0.0)]));
	plain(Def::new("composite", "Composite", "output").desc("The finished picture").props([PropDef::new("active", false), PropDef::new("use_alpha", true).desc("Take the cover too")]).inputs([S::color("Image", [0.0; 3])]));
	plain(Def::new("image_viewer", "Viewer", "output").desc("Shown in the image editor as \"Viewer\"").props([PropDef::new("active", false)]).inputs([S::color("Image", [0.0; 3])]));
	plain(
		Def::new("file_output", "File Output", "output")
			.desc("Writes pictures beside the render when frames are rendered")
			.props([
				PropDef::new("path", "//render/").desc("Folder, or start of the name; # marks become the frame"),
				PropDef { options: [("exr_multilayer", "OpenEXR, all in one"), ("exr", "OpenEXR"), ("png", "PNG"), ("png16", "PNG, 16 bit"), ("jpeg", "JPEG"), ("webp", "WebP")].map(|o| (o.0.to_string(), o.1.to_string())).to_vec(), ..PropDef::new("format", "png") },
				PropDef::new("slots", Value::List(vec!["Image".into()])).desc("Names of the pictures, or [name, kind] with kind color, float or vector"),
				PropDef::new("as_shown", true).label("With the view").desc("Files for screens get the view and look of the scene"),
				PropDef::new("full_float", false).desc("32 bits for colours in EXR files"),
				PropDef::new("quality", 90i64).range(1.0, 100.0).show_if("format=jpeg"),
			])
			.inputs([image("Image")]),
	);
	graph::register_dynamic("file_output", |_, _, n| Sockets { inputs: slots(n).into_iter().map(|(n, k)| slot(&n, k)).collect(), outputs: Vec::new() });
}
fn slot(n: &str, k: K) -> S {
	match k {
		K::Color => S::color(n, [0.0; 3]),
		K::Vector => S::vector(n, [0.0; 3]),
		_ => S::float(n, 0.0),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn pixels_have_numbers_of_their_own() {
		let mut seen = rustc_hash::FxHashSet::default();
		for i in 0..200u8 {
			// gone at the end of the turn: the next ones are likely to lie in the same place
			let p = Pixels::U8(vec![i; 64].into());
			let n = stamp(&p);
			assert_eq!(n, stamp(&p.clone()));
			assert!(seen.insert(n));
		}
	}
}
