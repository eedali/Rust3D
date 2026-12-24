//! Pictures of a project and their files: packing, reading again, finding, changing size and direction.
use crate::files::{find, write};
use anyhow::{Context, Result, bail};
use r3d_core::commands::wild;
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};

params! {
	struct Which {
		/// Names, `*` works; empty = all
		images: Vec<String>,
	}
	struct Unpack {
		/// Names, `*` works; empty = all packed ones
		images: Vec<String>,
		/// Where the files go; `//` stands for the folder of the project
		folder: String = "//textures".into(),
	}
	struct Reload {
		/// Names, `*` works; empty = all that have files
		images: Vec<String>,
		/// Read one image from this file from now on
		path: String,
	}
	struct Resize {
		image: String,
		width: u32,
		/// 0 = in proportion
		height: u32,
		/// Hard edges between the old pixels
		sharp: bool,
	}
	struct Turn {
		image: String,
		/// left becomes right
		x: bool,
		/// up becomes down
		y: bool,
		/// Quarter turns clockwise, after mirroring
		quarters: i32,
	}
	struct Invert {
		image: String,
		/// Which channels: rgb, a, r, gb ...
		channels: String = "rgb".into(),
	}
	struct Missing {
		/// Look for the files here and in all folders below; empty = only tell what is missing
		folder: String,
	}
}
fn pick(s: &Session, l: &[String]) -> Result<Vec<Id<Image>>> {
	if let Some(n) = l.iter().find(|n| !n.contains('*') && s.doc.find::<Image>(n).is_none()) {
		bail!("no image '{n}'");
	}
	Ok(s.doc.images.iter().filter(|(_, i)| l.is_empty() || l.iter().any(|w| wild(w, &i.name))).map(|x| x.0).collect())
}
fn read(s: &mut Session, id: Id<Image>) -> Result<()> {
	let i = s.doc.get(id).unwrap();
	let (p, space) = (file::place(&s.doc, &i.path), i.color_space);
	let (w, h, px) = r3d_nodes::commands::load_pixels_as(&p, space)?;
	let i = s.doc.get_mut(id).unwrap();
	(i.width, i.height, i.pixels, i.dirty) = (w, h, px, false);
	Ok(())
}
fn turning(i: &Image) -> bool {
	matches!(i.source, ImageSource::Movie | ImageSource::Sequence)
}
/// New pixels from old ones: `at` tells for a place in the new picture which old pixel it shows.
fn rearrange(i: &mut Image, w: usize, h: usize, at: impl Fn(usize, usize) -> usize) {
	let from: Vec<usize> = (0..w * h).map(|k| at(k % w, k / w)).collect();
	i.pixels = match &i.pixels {
		Pixels::U8(b) => Pixels::U8(from.iter().flat_map(|k| [b[k * 4], b[k * 4 + 1], b[k * 4 + 2], b[k * 4 + 3]]).collect::<Vec<_>>().into()),
		Pixels::F32(b) => Pixels::F32(from.iter().flat_map(|k| [b[k * 4], b[k * 4 + 1], b[k * 4 + 2], b[k * 4 + 3]]).collect::<Vec<_>>().into()),
		Pixels::None => Pixels::None,
	};
	(i.width, i.height, i.dirty) = (w as i32, h as i32, true);
}
/// An image that can be changed, with its pixels.
fn open(s: &mut Session, n: &str) -> Result<Id<Image>> {
	let id = find(s, n)?;
	if turning(s.doc.get(id).unwrap()) {
		bail!("'{n}' is a film or a row of pictures; only single images can be changed");
	}
	if s.doc.get(id).unwrap().pixels == Pixels::None {
		read(s, id)?;
	}
	Ok(id)
}
fn size(s: &Session, id: Id<Image>) -> Json {
	let i = s.doc.get(id).unwrap();
	json!({ "image": i.name, "width": i.width, "height": i.height })
}
/// Files by name below a folder.
fn search(dir: &Path, names: &mut std::collections::HashMap<String, Option<PathBuf>>, depth: u32) {
	for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
		let p = e.path();
		if p.is_dir() {
			if depth < 12 {
				search(&p, names, depth + 1);
			}
		} else if let Some(x) = names.get_mut(&e.file_name().to_string_lossy().to_lowercase()).filter(|x| x.is_none()) {
			*x = Some(p);
		}
	}
}

pub fn register(r: &mut Registry) {
	r.add::<Which, _, _>("image.list", "List Images", "Every image with its size, its file, whether it is packed into the project, missing, or painted and not saved.", |s, a| {
		let l: Vec<Json> = pick(s, &a.images)?
			.into_iter()
			.map(|id| {
				let i = s.doc.get(id).unwrap();
				let bytes = match &i.pixels { Pixels::U8(b) => b.len(), Pixels::F32(b) => b.len() * 4, Pixels::None => 0 };
				json!({ "name": i.name, "width": i.width, "height": i.height, "file": i.path, "source": s.doc.get_json(&format!("{}/source", s.doc.path_of(id.into()))).ok(), "packed": i.packed, "missing": !i.packed && !i.path.is_empty() && !file::place(&s.doc, &i.path).is_file(), "unsaved": i.dirty, "megabytes": bytes >> 20 })
			})
			.collect();
		Ok(json!({ "images": l }))
	})
	.no_undo();
	r.add::<Which, _, _>("image.pack", "Pack Images", "Keep the pixels of images inside the project file, so that it can travel alone.", |s, a| {
		let (mut n, mut left) = (0, Vec::new());
		for id in pick(s, &a.images)? {
			let i = s.doc.get(id).unwrap();
			if i.packed {
				continue;
			}
			let name = i.name.clone();
			if turning(i) {
				left.push(format!("{name}: films and rows of pictures stay in their files"));
				continue;
			}
			if i.pixels == Pixels::None && let Err(e) = read(s, id) {
				left.push(format!("{name}: {e:#}"));
				continue;
			}
			s.doc.get_mut(id).unwrap().packed = true;
			n += 1;
		}
		Ok(json!({ "packed": n, "left_out": left }))
	})
	.menu("File/External Data");
	r.add::<Unpack, _, _>("image.unpack", "Unpack Images", "Write packed images to files and use them from there.", |s, a| {
		let dir = s.abs_path(&a.folder);
		let mut out = Vec::new();
		for id in pick(s, &a.images)? {
			let i = s.doc.get(id).unwrap();
			if !i.packed || i.pixels == Pixels::None {
				continue;
			}
			let float = matches!(i.pixels, Pixels::F32(_));
			let stem: String = i.name.chars().map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
			let ext = Path::new(&stem).extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
			let fit = if float { ["exr", "hdr"].contains(&ext.as_str()) } else { ["png", "tga", "bmp", "tif", "tiff"].contains(&ext.as_str()) };
			let name = if fit { stem } else { format!("{stem}.{}", if float { "exr" } else { "png" }) };
			let p = dir.join(&name);
			write(i, &p)?;
			let path = if a.folder.starts_with("//") { format!("{}/{name}", a.folder.trim_end_matches('/')) } else { p.to_string_lossy().replace('\\', "/") };
			let i = s.doc.get_mut(id).unwrap();
			(i.packed, i.dirty, i.path) = (false, false, path.clone());
			if i.source == ImageSource::Generated {
				i.source = ImageSource::File;
			}
			out.push(path);
		}
		Ok(json!({ "files": out }))
	})
	.menu("File/External Data");
	r.add::<Reload, _, _>("image.reload", "Reload Images", "Read images from their files again, or one from another file. What was painted on them and not saved is lost.", |s, a| {
		let l = pick(s, &a.images)?;
		if !a.path.is_empty() {
			let [id] = l[..] else { bail!("name one image to give it another file") };
			let p = s.abs_path(&a.path);
			if !p.is_file() {
				bail!("{} is not there", p.display());
			}
			let i = s.doc.get_mut(id).unwrap();
			i.path = if a.path.starts_with("//") { a.path } else { p.to_string_lossy().replace('\\', "/") };
			if i.source == ImageSource::Generated {
				i.source = ImageSource::File;
			}
		}
		let (mut n, mut bad) = (0, Vec::new());
		for id in l {
			let i = s.doc.get(id).unwrap();
			if i.path.is_empty() || i.source == ImageSource::Generated || turning(i) {
				continue;
			}
			let name = i.name.clone();
			match read(s, id) {
				Ok(()) => n += 1,
				Err(e) => bad.push(format!("{name}: {e:#}")),
			}
		}
		if n == 0 && !bad.is_empty() {
			bail!("{}", bad.join("\n"));
		}
		Ok(json!({ "read": n, "problems": bad }))
	})
	.menu("File/External Data");
	r.add::<Resize, _, _>("image.resize", "Resize Image", "Give an image another size.", |s, a| {
		let id = open(s, &a.image)?;
		let i = s.doc.get_mut(id).unwrap();
		let (w, h) = (i.width.max(1) as u32, i.height.max(1) as u32);
		if a.width == 0 {
			bail!("`width` is missing");
		}
		let (nw, nh) = (a.width.min(16384), if a.height == 0 { (a.width as u64 * h as u64 / w as u64) as u32 } else { a.height }.clamp(1, 16384));
		let f = if a.sharp { ::image::imageops::FilterType::Nearest } else { ::image::imageops::FilterType::CatmullRom };
		i.pixels = match &i.pixels {
			Pixels::U8(b) => Pixels::U8(::image::imageops::resize(&::image::RgbaImage::from_raw(w, h, b.to_vec()).context("the image has the wrong size")?, nw, nh, f).into_raw().into()),
			Pixels::F32(b) => Pixels::F32(::image::imageops::resize(&::image::Rgba32FImage::from_raw(w, h, b.to_vec()).context("the image has the wrong size")?, nw, nh, f).into_raw().into()),
			Pixels::None => Pixels::None,
		};
		(i.width, i.height, i.dirty) = (nw as i32, nh as i32, true);
		Ok(size(s, id))
	})
	.menu("Image");
	r.add::<Turn, _, _>("image.flip", "Flip or Turn Image", "Mirror an image, turn it by quarters, or both.", |s, a| {
		let id = open(s, &a.image)?;
		let i = s.doc.get_mut(id).unwrap();
		let (w, h) = (i.width.max(1) as usize, i.height.max(1) as usize);
		let q = a.quarters.rem_euclid(4);
		let (nw, nh) = if q % 2 == 1 { (h, w) } else { (w, h) };
		rearrange(i, nw, nh, |x, y| {
			let (x, y) = match q {
				0 => (x, y),
				1 => (y, h - 1 - x),
				2 => (w - 1 - x, h - 1 - y),
				_ => (w - 1 - y, x),
			};
			(if a.y { h - 1 - y } else { y }) * w + if a.x { w - 1 - x } else { x }
		});
		Ok(size(s, id))
	})
	.menu("Image");
	r.add::<Invert, _, _>("image.invert", "Invert Image", "Turn the values of an image round: white becomes black.", |s, a| {
		let id = open(s, &a.image)?;
		if a.channels.is_empty() || a.channels.chars().any(|c| !"rgba".contains(c)) {
			bail!("channels: some of r, g, b, a");
		}
		let on = ["r", "g", "b", "a"].map(|c| a.channels.contains(c));
		let i = s.doc.get_mut(id).unwrap();
		match &mut i.pixels {
			Pixels::U8(b) => b.make_mut().iter_mut().enumerate().filter(|x| on[x.0 % 4]).for_each(|x| *x.1 = 255 - *x.1),
			Pixels::F32(b) => b.make_mut().iter_mut().enumerate().filter(|x| on[x.0 % 4]).for_each(|x| *x.1 = 1.0 - *x.1),
			Pixels::None => {}
		}
		i.dirty = true;
		Ok(size(s, id))
	})
	.menu("Image");
	r.add::<Missing, _, _>("file.find_missing", "Find Missing Files", "Tell which files of the project are gone, pictures, films and sounds, and look for them by name in a folder.", |s, a| {
		let gone = |p: &str| !p.is_empty() && !file::place(&s.doc, p).is_file();
		let images: Vec<_> = s.doc.images.iter().filter(|(_, i)| !i.packed && i.source != ImageSource::Generated && gone(&i.path)).map(|(id, i)| (DataRef::from(id), i.path.clone())).collect();
		let sounds: Vec<_> = s.doc.sounds.iter().filter(|(_, i)| gone(&i.path)).map(|(id, i)| (DataRef::from(id), i.path.clone())).collect();
		let l: Vec<_> = images.into_iter().chain(sounds).collect();
		if a.folder.is_empty() {
			return Ok(json!({ "missing": l.iter().map(|x| json!({ "item": s.doc.path_of(x.0), "file": x.1 })).collect::<Vec<_>>() }));
		}
		let dir = s.abs_path(&a.folder);
		if !dir.is_dir() {
			bail!("{} is no folder", dir.display());
		}
		let name = |p: &str| p.replace('\\', "/").rsplit('/').next().unwrap_or_default().to_lowercase();
		let mut names = l.iter().map(|x| (name(&x.1), None)).collect();
		search(&dir, &mut names, 0);
		let (mut found, mut left) = (Vec::new(), Vec::new());
		for (r, old) in l {
			let path = s.doc.path_of(r);
			let Some(Some(p)) = names.get(&name(&old)) else {
				left.push(json!({ "item": path, "file": old }));
				continue;
			};
			let p = p.to_string_lossy().replace('\\', "/");
			if let Some(i) = r.id::<Image>().filter(|_| r.kind == DataKind::Image) {
				s.doc.get_mut(i).unwrap().path.clone_from(&p);
				if !turning(s.doc.get(i).unwrap()) {
					read(s, i)?;
				}
			} else if let Some(i) = r.id::<Sound>() {
				s.doc.get_mut(i).unwrap().path.clone_from(&p);
			}
			found.push(json!({ "item": path, "file": p }));
		}
		Ok(json!({ "found": found, "missing": left }))
	})
	.menu("File/External Data");
}
