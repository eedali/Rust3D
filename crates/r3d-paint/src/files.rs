//! Images: new ones, from files, into files.
use crate::stroke::{Rgba, encode};
use anyhow::{Context, Result, anyhow, bail};
use glam::Vec4;
use r3d_core::*;
use serde_json::json;
use std::path::Path;

params! {
	struct New {
		name: String = "Image".into(),
		width: u32 = 1024,
		/// 0 = as the width
		height: u32,
		/// #rrggbb, a name, or linear numbers
		color: Rgba = Rgba([0.0, 0.0, 0.0, 1.0]),
		/// Numbers such as roughness or heights instead of colours
		data: bool,
		/// 32 bit per channel
		float: bool,
	}
	struct Open {
		path: String,
		/// Numbers such as roughness or normals; default: by the name of the file
		data: Option<bool>,
		/// Keep the pixels in the project
		pack: bool,
		/// The first of numbered pictures (name_0001.png), one for each frame. A film is known by its ending.
		sequence: bool,
	}
	struct Save {
		/// Name of the image
		image: String,
		/// .png, .jpg, .tga, .bmp, .webp, .tiff, .hdr or .exr; empty = the file it came from
		path: String,
		/// Go on using the image from that file
		link: bool = true,
	}
}
/// Pixels of an image in the form its file wants.
pub fn write(i: &Image, p: &Path) -> Result<()> {
	let (w, h) = (i.width.max(0) as usize, i.height.max(0) as usize);
	let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
	if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d)?;
	}
	let float = |k: usize| -> [f32; 4] {
		match &i.pixels {
			Pixels::F32(b) => [b[k * 4], b[k * 4 + 1], b[k * 4 + 2], b[k * 4 + 3]],
			Pixels::U8(b) => {
				let c = Vec4::new(b[k * 4] as f32, b[k * 4 + 1] as f32, b[k * 4 + 2] as f32, b[k * 4 + 3] as f32) / 255.0;
				if i.color_space == ColorSpace::Srgb { crate::stroke::decode(c) } else { c }.to_array()
			}
			Pixels::None => i.generated_color.to_array(),
		}
	};
	if w * h == 0 {
		bail!("the image '{}' is empty", i.name);
	}
	match ext.as_str() {
		"exr" => exr::prelude::write_rgba_file(p, w, h, |x, y| { let c = float(x + y * w); (c[0], c[1], c[2], c[3]) }).with_context(|| p.display().to_string())?,
		"hdr" => {
			let l: Vec<::image::Rgb<f32>> = (0..w * h).map(|k| { let c = float(k); ::image::Rgb([c[0], c[1], c[2]]) }).collect();
			::image::codecs::hdr::HdrEncoder::new(std::fs::File::create(p)?).encode(&l, w, h)?;
		}
		_ => {
			let bytes: Vec<u8> = match &i.pixels {
				Pixels::U8(b) => b.to_vec(),
				_ => (0..w * h).flat_map(|k| { let c = Vec4::from(float(k)); let c = if i.color_space == ColorSpace::Data { c } else { encode(c) }; (c.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5).to_array().map(|x| x as u8) }).collect(),
			};
			let im = ::image::RgbaImage::from_raw(w as u32, h as u32, bytes).context("the image has the wrong size")?;
			let solid = im.pixels().all(|p| p.0[3] == 255);
			let r = if solid || matches!(ext.as_str(), "jpg" | "jpeg" | "bmp") { ::image::DynamicImage::ImageRgba8(im).to_rgb8().save(p) } else { im.save(p) };
			r.with_context(|| p.display().to_string())?;
		}
	}
	Ok(())
}
pub(crate) fn find(s: &Session, n: &str) -> Result<Id<Image>> {
	s.doc.find::<Image>(n).ok_or_else(|| anyhow!("no image '{n}'"))
}
pub fn register(r: &mut Registry) {
	r.add::<New, _, _>("image.new", "New Image", "An image of one colour, to paint or bake on.", |s, a| {
		let (w, h) = (a.width.clamp(1, 16384), if a.height == 0 { a.width } else { a.height }.clamp(1, 16384));
		let c = Vec4::from(a.color);
		let n = (w * h) as usize;
		let space = if a.data { ColorSpace::Data } else if a.float { ColorSpace::Linear } else { ColorSpace::Srgb };
		let pixels = if a.float { Pixels::F32(a.color.0.repeat(n).into()) } else { Pixels::U8((if a.data { c } else { encode(c) }.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5).to_array().map(|x| x as u8).repeat(n).into()) };
		let id = s.doc.add(Image { name: a.name.clone(), source: ImageSource::Generated, color_space: space, width: w as i32, height: h as i32, generated_color: c, packed: true, pixels, ..Default::default() });
		Ok(json!({ "image": s.doc.get(id).unwrap().name }))
	});
	r.add::<Open, _, _>("image.open", "Open Image", "Take an image from a file into the project: a still, a film, or numbered pictures that change with the frames.", |s, a| {
		let p = s.abs_path(&a.path);
		let reel = file::reels().filter(|r| a.sequence || (r.is_film)(&p));
		let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		let low = name.to_lowercase();
		let data = a.data.unwrap_or_else(|| ["normal", "nor_", "_nor", "rough", "metal", "height", "disp", "_ao", "mask", "bump"].iter().any(|k| low.contains(k)));
		let light = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exr") || e.eq_ignore_ascii_case("hdr"));
		let space = if data { ColorSpace::Data } else if light { ColorSpace::Linear } else { ColorSpace::Srgb };
		let (width, height, pixels) = match reel {
			Some(r) => (r.frame)(&p, 0, space)?,
			None => r3d_nodes::commands::load_pixels_as(&p, space)?,
		};
		let mut i = Image { name, path: p.to_string_lossy().replace('\\', "/"), color_space: space, width, height, pixels, packed: a.pack && reel.is_none(), ..Default::default() };
		if let Some(r) = reel {
			i.source = if (r.is_film)(&p) { ImageSource::Movie } else { ImageSource::Sequence };
			i.frame_count = (r.count)(&p)?;
			i.frame_start = s.doc.active_scene().frame_start;
		}
		let id = s.doc.add(i);
		Ok(json!({ "image": s.doc.get(id).unwrap().name, "width": width, "height": height }))
	});
	r.add::<Save, _, _>("image.save", "Save Image", "Write an image, with everything painted on it, to a file.", |s, a| {
		let id = find(s, &a.image)?;
		let i = s.doc.get(id).unwrap();
		if a.path.is_empty() && i.path.is_empty() {
			bail!("`path` is missing: the image '{}' has no file yet", i.name);
		}
		let p = s.abs_path(if a.path.is_empty() { &i.path } else { &a.path });
		write(i, &p)?;
		if a.link {
			let i = s.doc.get_mut(id).unwrap();
			i.path = p.to_string_lossy().replace('\\', "/");
			i.dirty = false;
			if i.source == ImageSource::Generated {
				i.source = ImageSource::File;
			}
		}
		Ok(json!({ "path": p.to_string_lossy() }))
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::*;
	#[test]
	fn there_and_back() {
		let mut s = session(sheet());
		let d = std::env::temp_dir().join(format!("r3d-paint-{}", std::process::id()));
		for (ext, float) in [("png", false), ("tga", false), ("exr", true), ("hdr", true)] {
			run(&mut s, "image.new", json!({ "name": ext, "width": 9, "height": 5, "color": [0.5, 0.25, 1.0, 1.0], "float": float }));
			let p = d.join(format!("a.{ext}"));
			run(&mut s, "image.save", json!({ "image": ext, "path": p.to_string_lossy() }));
			let r = run(&mut s, "image.open", json!({ "path": p.to_string_lossy() }));
			let i = s.doc.get(s.doc.find::<Image>(r["image"].as_str().unwrap()).unwrap()).unwrap();
			let c = r3d_nodes::tex::image::Picture::new(i).unwrap().pixel(8, 4);
			assert!((i.width, i.height) == (9, 5) && c.abs_diff_eq(Vec4::new(0.5, 0.25, 1.0, 1.0), 0.01), "{ext} {c}");
		}
		std::fs::remove_dir_all(d).unwrap();
	}
}
