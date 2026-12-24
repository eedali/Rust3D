//! Files: pictures with alpha, SVG in and out, Lottie.
use super::*;
use crate::raster::View;
use crate::{Canvas, Picture, lottie, svg};
use rayon::prelude::*;
use serde_json::json;
use std::path::Path as FilePath;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Image {
	/// Drawing object; empty = the active one
	object: String,
	/// File; # stands for digits of the frame number: "out/walk_####.png". The ending decides: png, webp, jpg, apng (one moving picture)
	path: String,
	/// First frame; default: the present one
	start: Option<f64>,
	/// Last frame; default: the first
	end: Option<f64>,
	/// Every so many frames
	step: Option<f64>,
	/// Size of the picture; one of them is enough. Default: the canvas, or 1080 high
	width: Option<usize>,
	/// Height of the picture
	height: Option<usize>,
	/// The canvas of the drawing with its middle at 0, 0, instead of the box round the artwork; always so for drawings on the screen
	canvas: bool,
	/// Colour behind the drawing; empty = transparent
	background: Option<Color>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SvgIn {
	/// SVG file
	path: String,
	/// Or the SVG itself
	text: String,
	/// Name of the new drawing; default: that of the file
	name: String,
	/// Put it into this drawing instead of a new one; "active" = the active one
	into: String,
	/// The new drawing lies on the screen, one unit a pixel
	screen: bool,
	/// Middle of the picture
	at: [f32; 2],
	/// Height of the picture in units (default 2, or its own pixels on the screen)
	height: Option<f32>,
	/// Units per pixel of the file instead of a height
	scale: Option<f32>,
	/// Texts stay texts where possible, instead of becoming outlines
	live_text: bool,
	/// A layer for each named group at the top (default true)
	split: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SvgOut {
	/// Drawing object; empty = the active one
	object: String,
	/// File to write; empty = return the text
	path: String,
	/// Frame; default: the present one
	frame: Option<f64>,
	/// Pixels per unit; default 100, or 1 for drawings on the screen
	scale: Option<f32>,
	/// The whole canvas instead of the box round the artwork
	canvas: bool,
	/// Space round the artwork in pixels
	margin: f32,
	/// Texts as text for programs that have the fonts, instead of outlines
	live_text: bool,
	/// Colour behind everything
	background: Option<Color>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct LottieIn {
	/// Lottie file (.json)
	path: String,
	/// Or the JSON itself
	text: String,
	/// Name of the new drawing; default: that of the file
	name: String,
	/// Put it into this drawing instead of a new one; "active" = the active one
	into: String,
	/// The new drawing lies on the screen, one unit a pixel
	screen: bool,
	/// Middle of the picture
	at: [f32; 2],
	/// Height of the picture in units (default 2, or its own pixels on the screen)
	height: Option<f32>,
	/// Units per pixel of the file instead of a height
	scale: Option<f32>,
	/// Frame it starts at; default: the first of the scene
	start: Option<f64>,
	/// Play this part of the scene: set its last frame to the end of the animation
	range: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct LottieOut {
	/// Drawing object; empty = the active one
	object: String,
	/// File to write; empty = return the JSON
	path: String,
	/// First frame; default: that of the scene
	start: Option<f64>,
	/// Last frame; default: that of the scene
	end: Option<f64>,
	/// Pixels per unit; default 100, or 1 for drawings on the screen
	scale: Option<f32>,
	/// Width and height of the picture in units; default: the canvas, or the box round the artwork
	size: Option<[f32; 2]>,
}

fn write(path: &FilePath, data: &[u8]) -> Result<()> {
	if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d).map_err(|e| anyhow!("the folder {} cannot be made: {e}", d.display()))?;
	}
	std::fs::write(path, data).map_err(|e| anyhow!("{} cannot be written: {e}", path.display()))
}
fn need_path(s: &Session, p: &str) -> Result<std::path::PathBuf> {
	if p.is_empty() {
		bail!("give a file in `path`");
	}
	Ok(s.abs_path(p))
}
/// Put layers on top of a drawing. Its own names win; what refers to a renamed layer follows. Returns the new names.
fn join(d: &mut Drawing, l: &mut Vec<DrawingLayer>) -> Vec<String> {
	let mut renamed: Vec<(String, String)> = Vec::new();
	for l in l.iter() {
		let new = unique(&l.name, d.layers.iter().map(|l| l.name.as_str()).chain(renamed.iter().map(|r| r.1.as_str())));
		renamed.push((l.name.clone(), new));
	}
	let new = |n: &str| renamed.iter().find(|r| r.0 == n).map_or(n.to_string(), |r| r.1.clone());
	for l in l.iter_mut() {
		(l.name, l.parent) = (new(&l.name), new(&l.parent));
		l.masks.iter_mut().for_each(|m| *m = new(m));
	}
	d.active_layer = l.iter().rev().find(|l| !l.group && !l.mask_only).map_or(String::new(), |l| l.name.clone());
	d.layers.append(l);
	renamed.into_iter().map(|r| r.1).collect()
}
/// What the camera sees, for callouts on a drawing that lies on the screen.
fn camera(doc: &Document, t: f64, w: usize, h: usize) -> Option<View> {
	let world = r3d_eval::World::new(doc);
	r3d_eval::lens(doc, &world, r3d_eval::camera_at(doc, t), w as f32 / h.max(1) as f32).map(|l| View::of(&l, w, h))
}
fn encode(p: &Picture, ending: &str) -> Result<Vec<u8>> {
	use ::image::{ExtendedColorType, ImageEncoder};
	let (w, h) = (p.width as u32, p.height as u32);
	let mut out = Vec::new();
	match ending {
		"webp" => ::image::codecs::webp::WebPEncoder::new_lossless(&mut out).write_image(&p.rgba8(), w, h, ExtendedColorType::Rgba8)?,
		"jpg" | "jpeg" => {
			let rgb: Vec<u8> = p.rgba8().as_chunks::<4>().0.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();
			::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).write_image(&rgb, w, h, ExtendedColorType::Rgb8)?;
		}
		_ => out = svg::png(p.width, p.height, &p.rgba8()),
	}
	Ok(out)
}
fn picture(s: &mut Session, a: Image) -> Result<Json> {
	let path = need_path(s, &a.path)?;
	let (o, id) = drawing_of(s, &a.object)?;
	let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
	if !matches!(ending.as_str(), "png" | "webp" | "jpg" | "jpeg" | "apng") {
		bail!("the file must end in .png, .webp, .jpg or .apng");
	}
	let start = a.start.unwrap_or(now(s));
	let end = a.end.unwrap_or(start).max(start);
	let step = a.step.unwrap_or(1.0);
	if step <= 0.0 {
		bail!("step must be above 0");
	}
	let times: Vec<f64> = (0..).map(|i| start + i as f64 * step).take_while(|t| *t <= end + 1e-9).take(100_000).collect();
	let text = path.to_string_lossy().into_owned();
	let digits = text.matches('#').count();
	if times.len() > 1 && digits == 0 && ending != "apng" {
		bail!("several frames need #### in the file name for their numbers, or a file that ends in .apng");
	}
	let d = s.doc.drawings.get(id).unwrap();
	let plan = r3d_anim::Plan::new(&s.doc);
	let base = &s.doc;
	let at = |t: f64| {
		let mut x = base.clone();
		plan.apply(&mut x, t);
		x
	};
	// the part of the plane that is shown stays the same for all frames
	let (mid, size) = if d.screen_space || a.canvas {
		(Vec2::ZERO, d.canvas)
	} else {
		let b = times.par_iter().step_by(times.len().div_ceil(60)).filter_map(|t| { let x = at(*t); crate::paint::bounds(&Ctx::new(&x, x.drawings.get(id)?, *t)) }).reduce_with(|a, b| (a.0.min(b.0), a.1.max(b.1)));
		let b = b.ok_or_else(|| anyhow!("the drawing shows nothing at these frames"))?;
		(((b.0 + b.1) * 0.5).truncate(), (b.1 - b.0).truncate().max(Vec2::splat(1e-6)) * 1.04)
	};
	let ratio = size.x / size.y.max(1e-6);
	let (w, h) = match (a.width, a.height) {
		(Some(w), Some(h)) => (w, h),
		(Some(w), None) => (w, (w as f32 / ratio).round() as usize),
		(None, Some(h)) => ((h as f32 * ratio).round() as usize, h),
		_ if d.screen_space || a.canvas => (size.x.round() as usize, size.y.round() as usize),
		_ => ((1080.0 * ratio).round() as usize, 1080),
	};
	let (w, h) = (w.max(1), h.max(1));
	if w > 16384 || h > 16384 {
		bail!("{w} x {h} pixels is too large; give a width or height of at most 16384");
	}
	let paper = match &a.background {
		Some(c) => c.get()?,
		None => matches!(ending.as_str(), "jpg" | "jpeg").then_some(Vec4::ONE),
	};
	let paint = |t: f64| {
		let x = at(t);
		let k = Canvas { camera: d.screen_space.then(|| camera(&x, t, w, h)).flatten(), ..Canvas::new(w, h, mid, (w as f32 / size.x).min(h as f32 / size.y)) };
		let mut p = crate::paint_drawing(&x, id, o, t, &k);
		if let Some(c) = paper {
			p.over(c);
		}
		p
	};
	let mut files = Vec::new();
	if ending == "apng" {
		let fps = s.doc.active_scene().fps.max(0.01);
		let mut out = Vec::new();
		let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
		e.set_color(png::ColorType::Rgba);
		e.set_depth(png::BitDepth::Eight);
		e.set_animated(times.len() as u32, 0)?;
		e.set_frame_delay((step * 1000.0 / fps).round().clamp(1.0, 65535.0) as u16, 1000)?;
		let mut e = e.write_header()?;
		for t in times.chunks(16) {
			for p in t.par_iter().map(|t| paint(*t).rgba8()).collect::<Vec<_>>() {
				e.write_image_data(&p)?;
			}
		}
		e.finish()?;
		write(&path, &out)?;
		files.push(text);
	} else {
		let name = |t: f64| if digits > 0 { let i = text.find('#').unwrap(); let j = text.rfind('#').unwrap(); format!("{}{:0w$}{}", &text[..i], t.round() as i64, &text[j + 1..], w = digits) } else { text.clone() };
		for part in times.chunks(16) {
			let made: Vec<Result<String>> = part.par_iter().map(|t| { let n = name(*t); write(FilePath::new(&n), &encode(&paint(*t), &ending)?)?; Ok(n) }).collect();
			for f in made {
				files.push(f?);
			}
		}
	}
	Ok(json!({ "frames": times.len(), "size": [w, h], "first": files.first(), "last": files.last() }))
}

pub fn register(r: &mut Registry) {
	r.add::<Image, _, _>("drawing.export_image", "Export Drawing as Pictures", "Write the drawing alone, with transparency, as a picture, a numbered sequence or an animated PNG.", picture).menu("File/Export").no_undo().poll(has_drawing);
	r.add::<SvgIn, _, _>("svg.import", "Import SVG", "Read an SVG: paths, groups, transforms, styles, gradients, patterns, pictures, texts, clips, masks, blurs and shadows.", |s, a| {
		let (data, folder, stem) = if !a.text.is_empty() {
			(a.text.clone().into_bytes(), None, "SVG".to_string())
		} else {
			let p = need_path(s, &a.path)?;
			let d = std::fs::read(&p).map_err(|e| anyhow!("{} cannot be read: {e}", p.display()))?;
			(d, p.parent().map(FilePath::to_path_buf), p.file_stem().map_or("SVG".into(), |n| n.to_string_lossy().into_owned()))
		};
		let old = if a.into.is_empty() { None } else { Some(drawing_of(s, if a.into == "active" { "" } else { &a.into })?.1) };
		let screen = old.map_or(a.screen, |d| s.doc.drawings.get(d).unwrap().screen_space);
		let o = svg::Import {
			folder,
			scale: a.scale.or((screen && a.height.is_none()).then_some(1.0)),
			height: a.height.unwrap_or(2.0),
			at: Vec2::from(a.at).extend(0.0),
			live_text: a.live_text,
			split: a.split.unwrap_or(true),
			prefix: String::new(),
		};
		// read before anything is made, so that a bad file leaves nothing behind
		let mut i = svg::import(&mut s.doc, &data, &o)?;
		let (name, id) = match old {
			Some(d) => (None, d),
			None => {
				let n = if a.name.is_empty() { stem } else { a.name.clone() };
				let j = s.quiet("drawing.add", json!({ "name": n, "screen": screen, "canvas": screen.then(|| v2(i.size)) }))?;
				(j["name"].as_str().map(String::from), drawing_of(s, "")?.1)
			}
		};
		let (strokes, count) = (i.layers.iter().flat_map(|l| &l.frames).map(|f| f.strokes.len()).sum::<usize>(), i.layers.len());
		let t = now(s).round() as i32;
		let d = s.doc.drawings.get_mut(id).unwrap();
		if old.is_none() {
			d.layers.clear();
			// see-through parts look as they do in browsers
			d.screen_mixing = true;
		}
		if old.is_some() {
			i.layers.iter_mut().flat_map(|l| &mut l.frames).for_each(|f| f.frame = f.frame.max(t));
		}
		join(d, &mut i.layers);
		Ok(json!({ "name": name, "layers": count, "strokes": strokes, "size": v2(i.size), "not_imported": i.lost }))
	})
	.menu("File/Import");
	r.add::<SvgOut, _, _>("svg.export", "Export SVG", "Write the drawing at one frame as SVG.", |s, a| {
		let (o, id) = drawing_of(s, &a.object)?;
		let t = a.frame.unwrap_or(now(s));
		let mut doc = s.doc.clone();
		r3d_anim::Plan::new(&s.doc).apply(&mut doc, t);
		let d = doc.drawings.get(id).unwrap();
		let view = if d.screen_space { camera(&doc, t, d.canvas.x.max(1.0) as usize, d.canvas.y.max(1.0) as usize) } else { None };
		let background = match &a.background {
			Some(c) => c.get()?,
			None => None,
		};
		let e = svg::Export { time: t, scale: a.scale, canvas: a.canvas, margin: a.margin, live_text: a.live_text, background, object: o, view };
		let (text, lost) = svg::export(&doc, id, &e).unwrap();
		if a.path.is_empty() {
			return Ok(json!({ "svg": text, "approximated": lost }));
		}
		let p = s.abs_path(&a.path);
		write(&p, text.as_bytes())?;
		Ok(json!({ "path": p.to_string_lossy(), "bytes": text.len(), "approximated": lost }))
	})
	.menu("File/Export")
	.no_undo()
	.poll(has_drawing);
	r.add::<LottieIn, _, _>("lottie.import", "Import Lottie", "Read a Lottie animation: shapes, gradients, trims, repeaters, parents, compositions, mattes, masks, pictures and texts, with their movements as keys.", |s, a| {
		let (data, folder, stem) = if !a.text.is_empty() {
			(a.text.clone().into_bytes(), None, "Lottie".to_string())
		} else {
			let p = need_path(s, &a.path)?;
			let d = std::fs::read(&p).map_err(|e| anyhow!("{} cannot be read: {e}", p.display()))?;
			(d, p.parent().map(FilePath::to_path_buf), p.file_stem().map_or("Lottie".into(), |n| n.to_string_lossy().into_owned()))
		};
		let old = if a.into.is_empty() { None } else { Some(drawing_of(s, if a.into == "active" { "" } else { &a.into })?.1) };
		let screen = old.map_or(a.screen, |d| s.doc.drawings.get(d).unwrap().screen_space);
		let c = s.doc.active_scene();
		let o = lottie::import::Import { folder, scale: a.scale.or((screen && a.height.is_none()).then_some(1.0)), height: a.height.unwrap_or(2.0), at: Vec2::from(a.at), start: a.start.unwrap_or(c.frame_start as f64), fps: c.fps };
		let mut i = lottie::import::import(&mut s.doc, &data, &o)?;
		let (name, id) = match old {
			Some(d) => (None, d),
			None => {
				let n = if a.name.is_empty() { stem } else { a.name.clone() };
				let j = s.quiet("drawing.add", json!({ "name": n, "screen": screen, "canvas": screen.then(|| v2(i.size)) }))?;
				(j["name"].as_str().map(String::from), drawing_of(s, "")?.1)
			}
		};
		let (count, curves) = (i.layers.len(), i.curves.len());
		let drawings = i.layers.iter().map(|l| l.frames.len()).sum::<usize>();
		let d = s.doc.drawings.get_mut(id).unwrap();
		if old.is_none() {
			d.layers.clear();
			d.screen_mixing = true;
		}
		let names = join(d, &mut i.layers);
		for (l, path, k) in i.curves {
			crate::keys::put(&mut s.doc, id, &format!("{}/{path}", crate::keys::layer(&names[l])), k);
		}
		if a.range {
			s.doc.active_scene_mut().frame_end = (i.end.ceil() as i32 - 1).max(s.doc.active_scene().frame_start);
		}
		Ok(json!({ "name": name, "layers": count, "drawings": drawings, "curves": curves, "size": v2(i.size), "end": i.end, "not_imported": i.lost }))
	})
	.menu("File/Import");
	r.add::<LottieOut, _, _>("lottie.export", "Export Lottie", "Write the drawing with its animation as a Lottie file for web pages and apps.", |s, a| {
		let (o, id) = drawing_of(s, &a.object)?;
		let c = s.doc.active_scene();
		let d = s.doc.drawings.get(id).unwrap();
		let start = a.start.unwrap_or(c.frame_start as f64);
		let e = lottie::Export { start, end: a.end.unwrap_or(c.frame_end as f64).max(start), scale: a.scale, size: a.size.map(Vec2::from), object: o, camera: d.screen_space.then(|| d.canvas.x / d.canvas.y.max(1.0)) };
		let (j, lost) = lottie::export(&s.doc, id, &e).unwrap();
		let layers = j["layers"].as_array().map_or(0, Vec::len);
		if a.path.is_empty() {
			return Ok(json!({ "lottie": j, "layers": layers, "left_out": lost }));
		}
		let p = s.abs_path(&a.path);
		let text = serde_json::to_string(&j)?;
		write(&p, text.as_bytes())?;
		Ok(json!({ "path": p.to_string_lossy(), "bytes": text.len(), "layers": layers, "left_out": lost }))
	})
	.menu("File/Export")
	.no_undo()
	.poll(has_drawing);
}
