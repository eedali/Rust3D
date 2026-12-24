//! Wavefront OBJ with its MTL.
use crate::common::{Body, Look, Map, Space, bits, image_file, lines, material, normals_to_edges, same_points};
use anyhow::{Context, Result};
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{AttrData, ColorSpace, Document, Domain, Id, Material, Mesh, attr};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::fmt::Write;
use std::path::Path;

struct Part {
	name: String,
	/// position, uv, normal of every corner; 0 = none
	corners: Vec<[u32; 3]>,
	ends: Vec<u32>,
	mats: Vec<u32>,
	used: Vec<String>,
	lines: Vec<[u32; 2]>,
}
impl Part {
	fn new(name: &str) -> Part {
		Part { name: name.into(), corners: vec![], ends: vec![], mats: vec![], used: vec![], lines: vec![] }
	}
	fn empty(&self) -> bool {
		self.ends.is_empty() && self.lines.is_empty()
	}
}

/// Added to numbers that count back from the vertices read so far: those are only known within the piece.
const REL: i64 = 1 << 40;
enum Mark {
	Part(String),
	Material(String),
	Library(String),
	/// a chain of edges, and its line in the file
	Line(Vec<[i64; 3]>, u32),
}
/// A stretch of the file, read on its own.
#[derive(Default)]
struct Piece {
	p: Vec<Vec3>,
	c: Vec<Vec4>,
	t: Vec<Vec2>,
	n: Vec<Vec3>,
	corners: Vec<[i64; 3]>,
	ends: Vec<u32>,
	/// line in the file of every face
	rows: Vec<u32>,
	/// what comes before a face
	marks: Vec<(usize, Mark)>,
}
/// Places to cut the text: after a line that does not go on in the next one.
fn cuts(b: &[u8]) -> Vec<usize> {
	let n = if b.len() < 1 << 20 { 1 } else { rayon::current_num_threads() * 4 };
	let mut out = vec![0];
	for i in 1..n {
		let mut at = (b.len() * i / n).max(*out.last().unwrap());
		while let Some(k) = b[at..].iter().position(|c| *c == b'\n') {
			let end = at + k;
			at = end + 1;
			if !b[..end].ends_with(b"\\") && !b[..end].ends_with(b"\\\r") {
				break;
			}
		}
		if at > *out.last().unwrap() && at < b.len() {
			out.push(at);
		}
	}
	out.push(b.len());
	out
}
impl Piece {
	fn read(b: &[u8], first: usize, sp: &Space, split: bool, objects: bool) -> Result<Piece> {
		let mut o = Piece::default();
		let mut long = Vec::new();
		for (at, line) in b.split(|c| *c == b'\n').enumerate() {
			let mut l = line.trim_ascii();
			// a line may go on after a backslash
			if l.ends_with(b"\\") {
				long.extend_from_slice(&l[..l.len() - 1]);
				long.push(b' ');
				continue;
			}
			if !long.is_empty() {
				long.extend_from_slice(l);
				l = &long;
			}
			if !l.is_empty() && l[0] != b'#' {
				let s = std::str::from_utf8(l).map(std::borrow::Cow::Borrowed).unwrap_or_else(|_| String::from_utf8_lossy(l));
				let (key, rest) = s.split_once(|c: char| c.is_ascii_whitespace()).unwrap_or((&s, ""));
				let rest = rest.trim();
				let row = first + at;
				let bad = || format!("line {row}: {s}");
				let mut w = rest.split_ascii_whitespace().map(|v| v.parse::<f32>().ok());
				let mut f = || w.next().flatten();
				match key {
					"v" => {
						o.p.push(sp.to_ours(Vec3::new(f().with_context(bad)?, f().with_context(bad)?, f().with_context(bad)?)));
						if let (Some(r), Some(g), Some(b)) = (f(), f(), f()) {
							o.c.resize(o.p.len() - 1, Vec4::ONE);
							o.c.push(Vec4::new(r, g, b, 1.0));
						}
					}
					"vt" => o.t.push(Vec2::new(f().with_context(bad)?, f().unwrap_or(0.0))),
					"vn" => o.n.push(sp.turn(Vec3::new(f().with_context(bad)?, f().with_context(bad)?, f().with_context(bad)?))),
					"f" | "l" => {
						let start = o.corners.len();
						for w in rest.split_ascii_whitespace() {
							let mut k = [0i64; 3];
							for (i, (x, len)) in w.split('/').zip([o.p.len(), o.t.len(), o.n.len()]).enumerate() {
								if !x.is_empty() {
									let v: i64 = x.parse().with_context(bad)?;
									k[i] = if v < 0 { REL + len as i64 + v + 1 } else { v };
								}
							}
							o.corners.push(k);
						}
						if key == "l" {
							let l = o.corners.split_off(start);
							o.marks.push((o.ends.len(), Mark::Line(l, row as u32)));
						} else if o.corners.len() > start + 2 {
							o.ends.push(o.corners.len() as u32);
							o.rows.push(row as u32);
						} else {
							o.corners.truncate(start);
						}
					}
					"o" | "g" if split && (key == "o") == objects => o.marks.push((o.ends.len(), Mark::Part(rest.into()))),
					"usemtl" => o.marks.push((o.ends.len(), Mark::Material(rest.into()))),
					"mtllib" => o.marks.push((o.ends.len(), Mark::Library(rest.into()))),
					_ => {}
				}
			}
			long.clear();
		}
		if !o.c.is_empty() {
			o.c.resize(o.p.len(), Vec4::ONE);
		}
		Ok(o)
	}
}
/// Meshes of the file with the materials they use. `split`: by `o` lines, or else by `g`.
pub fn read(doc: &mut Document, path: &Path, sp: &Space, split: bool) -> Result<Vec<(Mesh, Vec<Id<Material>>)>> {
	let b = std::fs::read(path).with_context(|| path.display().to_string())?;
	let cuts = cuts(&b);
	let pieces: Vec<&[u8]> = cuts.windows(2).map(|w| &b[w[0]..w[1]]).collect();
	let objects = pieces.par_iter().any(|b| b.starts_with(b"o ") || b.windows(3).any(|w| w == b"\no "));
	let rows: Vec<usize> = pieces.par_iter().map(|b| b.iter().filter(|c| **c == b'\n').count()).collect();
	let rows: Vec<usize> = rows.iter().scan(1, |a, n| { let s = *a; *a += n; Some(s) }).collect();
	let pieces: Vec<Piece> = pieces.par_iter().zip(&rows).map(|(b, row)| Piece::read(b, *row, sp, split, objects)).collect::<Result<_>>()?;
	let (mut p, mut c, mut t, mut n): (Vec<Vec3>, Vec<Vec4>, Vec<Vec2>, Vec<Vec3>) = Default::default();
	let mut parts = vec![Part::new(&crate::common::stem(path))];
	let mut libs: Vec<String> = Vec::new();
	let mut mat = 0u32;
	let mut now = String::new();
	let total = [pieces.iter().map(|x| x.p.len()).sum(), pieces.iter().map(|x| x.t.len()).sum(), pieces.iter().map(|x| x.n.len()).sum::<usize>()];
	for x in pieces {
		let base = [p.len(), t.len(), n.len()];
		p.extend(x.p);
		t.extend(x.t);
		n.extend(x.n);
		if !x.c.is_empty() {
			c.resize(base[0], Vec4::ONE);
			c.extend(x.c);
		}
		// pictures and normals may be missing, places may not
		let fix = |k: &[i64; 3], row: u32| -> Result<[u32; 3]> {
			let mut o = [0; 3];
			for i in 0..3 {
				let v = if k[i] > REL / 2 { k[i] - REL + base[i] as i64 } else { k[i] };
				if v >= 1 && v <= total[i] as i64 {
					o[i] = v as u32;
				} else if i == 0 {
					anyhow::bail!("line {row}: vertex {v} does not exist");
				}
			}
			Ok(o)
		};
		let mut done = 0;
		for (upto, m) in x.marks.into_iter().map(|m| (m.0, Some(m.1))).chain([(x.ends.len(), None)]) {
			let part = parts.last_mut().unwrap();
			if upto > done {
				if part.used.is_empty() || part.used[mat as usize] != now {
					mat = part.used.iter().position(|u| *u == now).unwrap_or_else(|| {
						part.used.push(now.clone());
						part.used.len() - 1
					}) as u32;
				}
				let mut at = if done == 0 { 0 } else { x.ends[done - 1] as usize };
				for f in done..upto {
					let end = x.ends[f] as usize;
					for k in &x.corners[at..end] {
						part.corners.push(fix(k, x.rows[f])?);
					}
					at = end;
					part.ends.push(part.corners.len() as u32);
					part.mats.push(mat);
				}
				done = upto;
			}
			match m {
				Some(Mark::Line(l, row)) => {
					let l = l.iter().map(|k| fix(k, row)).collect::<Result<Vec<_>>>()?;
					part.lines.extend(l.windows(2).map(|w| [w[0][0], w[1][0]]));
				}
				Some(Mark::Part(name)) => {
					if part.empty() {
						part.name = name;
					} else {
						parts.push(Part::new(&name));
						mat = 0;
					}
				}
				Some(Mark::Material(name)) => now = name,
				Some(Mark::Library(name)) => libs.push(name),
				None => {}
			}
		}
	}
	// ---- materials
	let mut mats: FxHashMap<String, Id<Material>> = FxHashMap::default();
	for l in &libs {
		let f = path.with_file_name(l);
		match std::fs::read(&f) {
			Ok(b) => mtl(doc, &String::from_utf8_lossy(&b), &f, &mut mats),
			Err(e) => log::warn!("{}: {e}", f.display()),
		}
	}
	let mut out = Vec::new();
	for q in parts.iter().filter(|q| !q.empty()) {
		// only the vertices this part uses, in their order
		let mut at = vec![0u32; p.len() + 1];
		q.corners.iter().map(|c| c[0]).chain(q.lines.iter().flatten().copied()).for_each(|v| at[v as usize] = 1);
		let use_: Vec<u32> = (1..at.len() as u32).filter(|v| at[*v as usize] != 0).collect();
		use_.iter().enumerate().for_each(|(i, v)| at[*v as usize] = i as u32);
		let mut m = Mesh {
			name: q.name.clone(),
			positions: use_.iter().map(|v| p[*v as usize - 1]).collect::<Vec<_>>().into(),
			face_offsets: std::iter::once(0).chain(q.ends.iter().copied()).collect::<Vec<_>>().into(),
			corner_verts: q.corners.iter().map(|c| at[c[0] as usize]).collect::<Vec<_>>().into(),
			..Default::default()
		};
		m.rebuild_edges(&q.lines.iter().map(|l| l.map(|v| at[v as usize])).collect::<Vec<_>>());
		if q.corners.iter().any(|c| c[1] > 0) {
			let v: Vec<Vec2> = q.corners.iter().map(|c| if c[1] > 0 { t[c[1] as usize - 1] } else { Vec2::ZERO }).collect();
			m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(v.into()));
			m.active_uv = attr::UV.into();
		}
		if !c.is_empty() {
			c.resize(p.len(), Vec4::ONE);
			m.set_attr(attr::COLOR, Domain::Vertex, AttrData::Vec4(use_.iter().map(|v| c[*v as usize - 1]).collect::<Vec<_>>().into()));
			m.active_color = attr::COLOR.into();
		}
		if q.used.len() > 1 {
			m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(q.mats.iter().map(|m| *m as i32).collect::<Vec<_>>().into()));
		}
		if !q.corners.is_empty() && q.corners.iter().all(|c| c[2] > 0) {
			normals_to_edges(&mut m, q.corners.iter().map(|c| n[c[2] as usize - 1]).collect());
		}
		let l = if q.used.len() == 1 && q.used[0].is_empty() { vec![] } else {
			q.used.iter().map(|u| *mats.entry(u.clone()).or_insert_with(|| doc.add(material(&Look { name: if u.is_empty() { "Material".into() } else { u.clone() }, ..Default::default() })))).collect()
		};
		out.push((m, l));
	}
	Ok(out)
}

fn mtl(doc: &mut Document, s: &str, file: &Path, out: &mut FxHashMap<String, Id<Material>>) {
	let mut l: Option<Look> = None;
	let mut maps: Vec<(&'static str, String, ColorSpace)> = Vec::new();
	let mut done = |doc: &mut Document, l: Option<Look>, maps: &mut Vec<(&'static str, String, ColorSpace)>| {
		let Some(mut l) = l else { return };
		for (input, f, space) in maps.drain(..) {
			let f = f.replace('\\', "/");
			let p = file.with_file_name(&f);
			match image_file(doc, &p, space) {
				Ok(i) => l.maps.push(Map::new(input, i, if input == "Alpha" { "r" } else { "" })),
				Err(e) => log::warn!("{e:#}"),
			}
		}
		out.insert(l.name.clone(), doc.add(material(&l)));
	};
	let (mut ambient, mut exact) = (1.0f32, (false, false));
	for line in s.lines() {
		let line = line.trim();
		let Some((k, v)) = line.split_once(|c: char| c.is_ascii_whitespace()) else { continue };
		let v = v.trim();
		if k == "newmtl" {
			done(doc, l.take(), &mut maps);
			l = Some(Look { name: v.into(), ..Default::default() });
			(ambient, exact) = (1.0, (false, false));
			continue;
		}
		let Some(l) = &mut l else { continue };
		let f = |i: usize| v.split_ascii_whitespace().nth(i).and_then(|x| x.parse::<f32>().ok());
		let rgb = || Some(Vec3::new(f(0)?, f(1).or(f(0))?, f(2).or(f(0))?));
		// options such as -bm 0.3 come before the name of the file
		let pic = || {
			let mut w: Vec<&str> = v.split_ascii_whitespace().collect();
			while w.len() > 1 && w[0].starts_with('-') {
				let n = match w[0] { "-o" | "-s" | "-t" => 1 + w[1..].iter().take(3).filter(|x| x.parse::<f32>().is_ok()).count(), "-mm" => 3, _ => 2 };
				w.drain(..n.min(w.len() - 1));
			}
			w.join(" ")
		};
		match k.to_ascii_lowercase().as_str() {
			"kd" => l.base = rgb().unwrap_or(Vec3::splat(0.8)).extend(l.base.w),
			"ke" => l.emission = rgb().unwrap_or_default(),
			"d" => l.base.w = f(0).unwrap_or(1.0),
			"tr" => l.base.w = 1.0 - f(0).unwrap_or(0.0),
			"ka" => ambient = rgb().map_or(1.0, |v| v.element_sum() / 3.0).clamp(0.0, 1.0),
			// mirrors of the old model are metals, as strong as their ambient colour
			"illum" if !exact.1 => l.metallic = if f(0) == Some(3.0) { ambient } else { 0.0 },
			"ns" if !exact.0 => l.roughness = 1.0 - (f(0).unwrap_or(0.0).clamp(0.0, 1000.0) / 1000.0).sqrt(),
			"ks" => l.specular = rgb().map_or(0.5, |v| v.max_element()).clamp(0.0, 1.0),
			"ni" => l.ior = f(0).unwrap_or(1.5).max(1.0),
			"pr" => (l.roughness, exact.0) = (f(0).unwrap_or(0.5), true),
			"pm" => (l.metallic, exact.1) = (f(0).unwrap_or(0.0), true),
			"pc" => l.coat = f(0).unwrap_or(0.0),
			"pcr" => l.coat_roughness = f(0).unwrap_or(0.03),
			"map_kd" => maps.push(("Base Color", pic(), ColorSpace::Srgb)),
			"map_ke" => maps.push(("Emission Color", pic(), ColorSpace::Srgb)),
			"map_pr" | "map_ns" => maps.push(("Roughness", pic(), ColorSpace::Data)),
			"map_pm" | "refl" => maps.push(("Metallic", pic(), ColorSpace::Data)),
			"map_d" => maps.push(("Alpha", pic(), ColorSpace::Data)),
			"norm" | "map_kn" => maps.push(("Normal", pic(), ColorSpace::Data)),
			"map_bump" | "bump" => {
				let p = pic();
				// many programs write normal maps here
				maps.push((if p.to_lowercase().contains("norm") || p.to_lowercase().contains("_n.") { "Normal" } else { "Bump" }, p, ColorSpace::Data));
			}
			_ => {}
		}
	}
	done(doc, l, &mut maps);
}

fn number(s: &mut String, mut n: usize) {
	let (mut b, mut i) = ([0u8; 20], 20);
	loop {
		i -= 1;
		b[i] = b'0' + (n % 10) as u8;
		n /= 10;
		if n == 0 {
			break;
		}
	}
	b[i..].iter().for_each(|c| s.push(*c as char));
}
/// A blank and a number between -1 and 1 with six digits.
fn six(s: &mut String, x: f32) {
	let n = (x.clamp(-1.0, 1.0) as f64 * 1e6).round() as i64;
	s.push_str(if n < 0 { " -" } else { " " });
	let n = n.unsigned_abs() as usize;
	s.push(if n >= 1_000_000 { '1' } else { '0' });
	s.push('.');
	let mut d = 100_000;
	while d > 0 {
		s.push((b'0' + (n / d % 10) as u8) as char);
		d /= 10;
	}
}
pub fn write(doc: &Document, l: &[Body], sp: &Space, path: &Path) -> Result<()> {
	let lib = path.with_extension("mtl");
	let mut out = vec![format!("# Rust3D\nmtllib {}\n", lib.file_name().unwrap_or_default().to_string_lossy())];
	let (mut vp, mut vt, mut vn) = (1usize, 1usize, 1usize);
	let mut used: Vec<Id<Material>> = Vec::new();
	let word = |n: &str| n.split_ascii_whitespace().collect::<Vec<_>>().join("_");
	for b in l {
		let m = &b.mesh;
		out.push(format!("o {}\n", word(&b.name)));
		let col = m.attrs.get(attr::COLOR).filter(|a| a.domain == Domain::Vertex);
		out.extend(lines(m.verts(), |s, i| {
			let p = sp.to_file(b.matrix.transform_point3(m.positions[i]));
			let _ = write!(s, "v {} {} {}", p.x, p.y, p.z);
			if let Some(c) = col.map(|c| c.data.get4(i)) {
				let _ = write!(s, " {} {} {}", c.x, c.y, c.z);
			}
			s.push('\n');
		}));
		let turn = b.matrix.inverse().transpose();
		let nor: Vec<Vec3> = b.normals.par_iter().with_min_len(8192).map(|n| sp.back(turn.transform_vector3(*n).normalize_or_zero())).collect();
		let (nmap, nfirst) = same_points(nor.len(), |i| bits(nor[i]));
		out.extend(lines(nfirst.len(), |s, i| {
			s.push_str("vn");
			nor[nfirst[i] as usize].to_array().iter().for_each(|x| six(s, *x));
			s.push('\n');
		}));
		let uv = m.uvs().filter(|u| u.len() == m.corners());
		let tmap = uv.map(|u| {
			let (map, first) = same_points(u.len(), |i| (u[i] + 0.0).to_array().map(f32::to_bits));
			out.extend(lines(first.len(), |s, i| {
				let u = u[first[i] as usize];
				let _ = writeln!(s, "vt {} {}", u.x, u.y);
			}));
			(map, first.len())
		});
		let flip = crate::common::flipped(&b.matrix);
		let mut order: Vec<u32> = (0..m.faces() as u32).collect();
		order.sort_by_key(|f| m.material_of(*f as usize));
		for g in order.chunk_by(|a, b| m.material_of(*a as usize) == m.material_of(*b as usize)) {
			if let Some(Some(id)) = b.materials.get(m.material_of(g[0] as usize))
				&& let Some(x) = doc.materials.get(*id)
			{
				out.push(format!("usemtl {}\n", word(&x.name)));
				if !used.contains(id) {
					used.push(*id);
				}
			}
			out.extend(lines(g.len(), |s, i| {
				s.push('f');
				let r = m.face_range(g[i] as usize);
				for k in 0..r.len() {
					let c = if flip { r.end - 1 - k } else { r.start + k };
					s.push(' ');
					number(s, m.corner_verts[c] as usize + vp);
					s.push('/');
					if let Some((t, _)) = &tmap {
						number(s, t[c] as usize + vt);
					}
					s.push('/');
					number(s, nmap[c] as usize + vn);
				}
				s.push('\n');
			}));
		}
		// edges without a face
		let mut has = vec![false; m.edges.len()];
		m.corner_edges.iter().for_each(|e| has[*e as usize] = true);
		let mut s = String::new();
		for (e, _) in m.edges.iter().zip(&has).filter(|x| !x.1) {
			let _ = writeln!(s, "l {} {}", e[0] as usize + vp, e[1] as usize + vp);
		}
		out.push(s);
		vp += m.verts();
		vn += nfirst.len();
		vt += tmap.map_or(0, |t| t.1);
	}
	crate::common::write_parts(path, &out)?;
	// ---- materials and their pictures beside it
	let mut s = String::from("# Rust3D\n");
	let mut pics: FxHashMap<Id<r3d_core::Image>, String> = FxHashMap::default();
	for id in used {
		let l = crate::common::look_of(doc, id);
		let e = l.emission * l.emission_strength;
		let _ = writeln!(s, "\nnewmtl {}\nKd {} {} {}\nKs {} {} {}\nKe {} {} {}\nNs {}\nNi {}\nd {}\nillum {}\nPr {}\nPm {}", word(&l.name), l.base.x, l.base.y, l.base.z, l.specular, l.specular, l.specular, e.x, e.y, e.z, (1.0 - l.roughness).powi(2) * 1000.0, l.ior, l.base.w, if l.metallic > 0.5 { 3 } else { 2 }, l.roughness, l.metallic);
		for q in &l.maps {
			let key = match q.input { "Base Color" => "map_Kd", "Emission Color" => "map_Ke", "Roughness" => "map_Pr", "Metallic" => "map_Pm", "Alpha" => "map_d", "Normal" => "norm", _ => continue };
			let f = match pics.get(&q.image) {
				Some(f) => f.clone(),
				None => {
					let i = doc.images.get(q.image).context("a picture is missing")?;
					let (w, h, b) = crate::common::pixels(i)?;
					let f = format!("{}.png", word(&crate::common::stem(Path::new(&i.name))));
					crate::common::write(&path.with_file_name(&f), &crate::common::png(w, h, &b)?)?;
					pics.insert(q.image, f.clone());
					f
				}
			};
			let _ = writeln!(s, "{key} {f}");
		}
	}
	crate::common::write(&lib, s.as_bytes())
}
