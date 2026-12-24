//! Writing pictures: PNG, JPEG, WebP, EXR with layers, and the raw layers of the older darkroom.
use crate::film::Developed;
use crate::tracer::Layers;
use anyhow::{Context, Result, bail};
use glam::Vec4;
use half::f16;
use r3d_core::{DisplaySpace, FileFormat};
use rayon::prelude::*;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

pub fn extension(f: FileFormat) -> &'static str {
	match f {
		FileFormat::Png | FileFormat::Png16 => "png",
		FileFormat::Jpeg => "jpg",
		FileFormat::Exr | FileFormat::ExrMultilayer => "exr",
		FileFormat::Webp => "webp",
		FileFormat::Mp4 => "mp4",
	}
}
/// Write next to the target and rename, so that a half written file never looks finished.
pub fn whole(p: &Path, f: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
	if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d).with_context(|| d.display().to_string())?;
	}
	let mut t = p.as_os_str().to_owned();
	t.push(".part");
	let t = PathBuf::from(t);
	f(&t).and_then(|_| std::fs::rename(&t, p).map_err(Into::into)).inspect_err(|_| {
		let _ = std::fs::remove_file(&t);
	}).with_context(|| format!("writing {}", p.display()))
}
pub fn png(p: &Path, w: usize, h: usize, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Result<()> {
	png_for(p, w, h, color, depth, data, DisplaySpace::Srgb)
}
/// A picture for a certain screen; the file says for which.
pub fn png_for(p: &Path, w: usize, h: usize, color: png::ColorType, depth: png::BitDepth, data: &[u8], d: DisplaySpace) -> Result<()> {
	whole(p, |p| {
		let f = BufWriter::with_capacity(1 << 20, std::fs::File::create(p)?);
		let mut e = png::Encoder::new(f, w as u32, h as u32);
		e.set_color(color);
		e.set_depth(depth);
		if d == DisplaySpace::Srgb {
			e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
		} else {
			let q = crate::color::view::gamut(d).primaries().0.map(|c| (c[0] as f32, c[1] as f32));
			e.set_source_chromaticities(png::SourceChromaticities::new(q[3], q[0], q[1], q[2]));
			e.set_source_gamma(png::ScaledFloat::new(match d {
				DisplaySpace::Rec1886 | DisplaySpace::Rec2020 => 1.0 / 2.4,
				DisplaySpace::P3D65 => 1.0 / 2.6,
				_ => 1.0 / 2.2,
			}));
		}
		e.set_compression(png::Compression::Fast);
		let mut e = e.write_header()?;
		// colour description by the numbers of ITU-T H.273: primaries, curve
		if let Some((a, b)) = match d {
			DisplaySpace::DisplayP3 => Some((12, 13)),
			DisplaySpace::Rec1886 => Some((1, 1)),
			DisplaySpace::Rec2020 => Some((9, 1)),
			DisplaySpace::Rec2100Pq => Some((9, 16)),
			DisplaySpace::Rec2100Hlg => Some((9, 18)),
			_ => None,
		} {
			e.write_chunk(png::chunk::ChunkType(*b"cICP"), &[a, b, 0, 1])?;
		}
		e.write_image_data(data)?;
		e.finish()?;
		Ok(())
	})
}

/// Save a developed picture. `alpha` adds transparency where the format has it.
pub fn save(p: &Path, d: &mut Developed, alpha: Option<&[f32]>, format: FileFormat, quality: i32) -> Result<()> {
	use png::{BitDepth, ColorType};
	let (w, h) = (d.width, d.height);
	// colours of a transparent picture are premultiplied by nature; files want them straight
	if let Some(a) = alpha {
		d.rgb.par_chunks_exact_mut(3).zip(a).for_each(|(p, a)| {
			if *a > 1e-4 && *a < 1.0 {
				p.iter_mut().for_each(|v| *v = (*v / a).min(1.0));
			}
		});
	}
	match format {
		FileFormat::Png => {
			let b = d.bytes();
			match alpha {
				Some(a) => {
					let b: Vec<u8> = b.as_chunks::<3>().0.iter().zip(a).flat_map(|(p, a)| [p[0], p[1], p[2], (a * 255.0 + 0.5) as u8]).collect();
					png_for(p, w, h, ColorType::Rgba, BitDepth::Eight, &b, d.display)
				}
				None => png_for(p, w, h, ColorType::Rgb, BitDepth::Eight, &b, d.display),
			}
		}
		FileFormat::Png16 => {
			let v = d.words();
			let b: Vec<u8> = match alpha {
				Some(a) => v.as_chunks::<3>().0.iter().zip(a).flat_map(|(p, a)| [p[0], p[1], p[2], (a * 65535.0 + 0.5) as u16]).flat_map(u16::to_be_bytes).collect(),
				None => v.into_iter().flat_map(u16::to_be_bytes).collect(),
			};
			png_for(p, w, h, if alpha.is_some() { ColorType::Rgba } else { ColorType::Rgb }, BitDepth::Sixteen, &b, d.display)
		}
		FileFormat::Jpeg => {
			let b = d.bytes();
			whole(p, |p| {
				let f = BufWriter::new(std::fs::File::create(p)?);
				image::codecs::jpeg::JpegEncoder::new_with_quality(f, quality.clamp(1, 100) as u8).encode(&b, w as u32, h as u32, image::ExtendedColorType::Rgb8)?;
				Ok(())
			})
		}
		FileFormat::Webp => {
			let b = d.bytes();
			whole(p, |p| {
				let f = BufWriter::new(std::fs::File::create(p)?);
				image::codecs::webp::WebPEncoder::new_lossless(f).encode(&b, w as u32, h as u32, image::ExtendedColorType::Rgb8)?;
				Ok(())
			})
		}
		f => bail!("a single developed picture cannot be written as {f:?}"),
	}
}

/// Scene light as OpenEXR: only the picture, or every layer with its own name.
pub fn exr(p: &Path, l: &Layers, clean: Option<&[f32]>, drawn: Option<&[Vec4]>, multilayer: bool) -> Result<()> {
	use exr::prelude::*;
	let (w, h) = (l.width, l.height);
	let half = |v: &[f32], c: usize, n: usize| -> FlatSamples { FlatSamples::F16(v.par_iter().skip(c).step_by(n).map(|v| f16::from_f32(*v)).collect()) };
	let layer = |name: Option<&str>, chans: Vec<(&str, FlatSamples)>| {
		let list: SmallVec<[AnyChannel<FlatSamples>; 4]> = chans.into_iter().map(|(n, s)| AnyChannel::new(n, s)).collect();
		let a = LayerAttributes { layer_name: name.map(Text::from), ..Default::default() };
		Layer::new((w, h), a, Encoding::SMALL_LOSSLESS, AnyChannels::sort(list))
	};
	let rgb = |v: &[f32], n: [&'static str; 3]| (0..3).map(|c| (n[c], half(v, c, 3))).collect::<Vec<_>>();
	const C: [&str; 3] = ["R", "G", "B"];
	let (mut light, mut alpha) = (clean.unwrap_or(&l.color).to_vec(), l.alpha.clone());
	if let Some(d) = drawn.filter(|_| !multilayer) {
		light.par_chunks_exact_mut(3).zip(&mut alpha).zip(d).for_each(|((c, a), d)| {
			c.iter_mut().zip(d.to_array()).for_each(|(c, x)| *c = *c * (1.0 - d.w) + x);
			*a += (1.0 - *a) * d.w;
		});
	}
	let mut main = rgb(&light, C);
	main.push(("A", half(&alpha, 0, 1)));
	whole(p, |p| {
		if !multilayer {
			Image::from_layer(layer(None, main)).write().to_file(p)?;
			return Ok(());
		}
		let mut list = vec![layer(Some("Combined"), main), layer(Some("Albedo"), rgb(&l.albedo, C)), layer(Some("Normal"), rgb(&l.normal, ["X", "Y", "Z"]))];
		if clean.is_some() {
			list.push(layer(Some("Noisy"), rgb(&l.color, C)));
		}
		if let Some(d) = drawn {
			let v: &[f32] = bytemuck::cast_slice(d);
			list.push(layer(Some("Drawings"), ["R", "G", "B", "A"].into_iter().enumerate().map(|(i, n)| (n, half(v, i, 4))).collect()));
		}
		for p in l.more.iter().filter(|p| p.name != "Albedo" && p.name != "Normal") {
			let n = p.channels.len();
			// places, numbers and hashes need every bit
			let exact = p.names.is_some() || p.channels[0] != "R";
			let chans = p.channels.iter().enumerate().map(|(i, c)| (*c, if exact { FlatSamples::F32(p.data.par_iter().skip(i).step_by(n).copied().collect()) } else { half(&p.data, i, n) })).collect();
			let mut x = layer(Some(&p.name), chans);
			if let Some(names) = &p.names {
				let key = format!("{:08x}", crate::passes::hash(&names.layer))[..7].to_string();
				let manifest: serde_json::Map<String, serde_json::Value> = names.list.iter().map(|(n, h)| (n.clone(), format!("{h:08x}").into())).collect();
				for (k, v) in [("name", names.layer.clone()), ("hash", "MurmurHash3_32".into()), ("conversion", "uint32_to_float32".into()), ("manifest", serde_json::Value::from(manifest).to_string())] {
					x.attributes.other.insert(Text::from(format!("cryptomatte/{key}/{k}").as_str()), AttributeValue::Text(Text::from(v.as_str())));
				}
			}
			list.push(x);
		}
		Image::from_layers(ImageAttributes::new(IntegerBounds::from_dimensions((w, h))), list).write().to_file(p)?;
		Ok(())
	})
}

/// Three half float files (light, albedo, normal; bottom row first) and a small JSON next to them.
pub fn raw(base: &Path, l: &Layers, samples: u32, frame: i64) -> Result<()> {
	for (k, v) in [&l.color, &l.albedo, &l.normal].into_iter().enumerate() {
		let mut b: Vec<f16> = Vec::with_capacity(v.len());
		v.chunks_exact(l.width * 3).rev().for_each(|r| b.extend(r.iter().map(|x| f16::from_f32(*x))));
		let mut f = base.as_os_str().to_owned();
		f.push(format!(".{k}.f16"));
		whole(Path::new(&f), |p| Ok(std::fs::write(p, bytemuck::cast_slice(&b))?))?;
	}
	let mut f = base.as_os_str().to_owned();
	f.push(".json");
	whole(Path::new(&f), |p| {
		let mut f = std::fs::File::create(p)?;
		write!(f, "{{\"width\":{},\"height\":{},\"spp\":{samples},\"frame\":{frame},\"half\":true}}", l.width, l.height)?;
		Ok(())
	})
}
