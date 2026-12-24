//! PLY: scans, point clouds and coloured meshes.
use crate::common::{Body, Space, same_points};
use anyhow::{Context, Result, bail, ensure};
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Domain, Mesh, attr};
use std::fmt::Write;
use std::hash::Hasher;

#[derive(Clone, Copy)]
enum Ty {
	I8,
	U8,
	I16,
	U16,
	I32,
	U32,
	F32,
	F64,
}
impl Ty {
	fn of(s: &str) -> Result<Ty> {
		Ok(match s {
			"char" | "int8" => Ty::I8,
			"uchar" | "uint8" => Ty::U8,
			"short" | "int16" => Ty::I16,
			"ushort" | "uint16" => Ty::U16,
			"int" | "int32" => Ty::I32,
			"uint" | "uint32" => Ty::U32,
			"float" | "float32" => Ty::F32,
			"double" | "float64" => Ty::F64,
			_ => bail!("unknown number type {s}"),
		})
	}
	fn size(self) -> usize {
		match self {
			Ty::I8 | Ty::U8 => 1,
			Ty::I16 | Ty::U16 => 2,
			Ty::F64 => 8,
			_ => 4,
		}
	}
}
struct Prop {
	name: String,
	ty: Ty,
	/// type of the length, when this is a list
	list: Option<Ty>,
}
struct Element {
	name: String,
	count: usize,
	props: Vec<Prop>,
}
enum Src<'a> {
	Text(std::str::SplitAsciiWhitespace<'a>),
	Bin(&'a [u8], bool),
}
impl Src<'_> {
	fn next(&mut self, t: Ty) -> Result<f64> {
		match self {
			Src::Text(w) => w.next().context("the file ends too early")?.parse().context("not a number"),
			Src::Bin(b, big) => {
				let n = t.size();
				ensure!(b.len() >= n, "the file ends too early");
				let (a, rest) = b.split_at(n);
				*b = rest;
				let mut x = [0u8; 8];
				x[..n].copy_from_slice(a);
				if *big {
					x[..n].reverse();
				}
				let four = [x[0], x[1], x[2], x[3]];
				Ok(match t {
					Ty::I8 => x[0] as i8 as f64,
					Ty::U8 => x[0] as f64,
					Ty::I16 => i16::from_le_bytes([x[0], x[1]]) as f64,
					Ty::U16 => u16::from_le_bytes([x[0], x[1]]) as f64,
					Ty::I32 => i32::from_le_bytes(four) as f64,
					Ty::U32 => u32::from_le_bytes(four) as f64,
					Ty::F32 => f32::from_le_bytes(four) as f64,
					Ty::F64 => f64::from_le_bytes(x),
				})
			}
		}
	}
}

pub fn read(b: &[u8], name: &str, sp: &Space, merge: bool) -> Result<Mesh> {
	ensure!(b.starts_with(b"ply"), "not a PLY file");
	let end = b.windows(10).position(|w| w == b"end_header").context("the header does not end")?;
	let body = end + b[end..].iter().position(|c| *c == b'\n').context("the header does not end")? + 1;
	let head = String::from_utf8_lossy(&b[..end]).into_owned();
	let mut format = "ascii".to_string();
	let mut el: Vec<Element> = Vec::new();
	for l in head.lines() {
		let w: Vec<&str> = l.split_ascii_whitespace().collect();
		match w.as_slice() {
			["format", f, ..] => format = f.to_string(),
			["element", n, c] => el.push(Element { name: n.to_string(), count: c.parse()?, props: vec![] }),
			["property", "list", n, t, name] => el.last_mut().context("a property without an element")?.props.push(Prop { name: name.to_string(), ty: Ty::of(t)?, list: Some(Ty::of(n)?) }),
			["property", t, name] => el.last_mut().context("a property without an element")?.props.push(Prop { name: name.to_string(), ty: Ty::of(t)?, list: None }),
			_ => {}
		}
	}
	let text;
	let mut src = match format.as_str() {
		"ascii" => {
			text = String::from_utf8_lossy(&b[body..]).into_owned();
			Src::Text(text.split_ascii_whitespace())
		}
		"binary_little_endian" => Src::Bin(&b[body..], false),
		"binary_big_endian" => Src::Bin(&b[body..], true),
		f => bail!("unknown PLY format {f}"),
	};
	let (mut pos, mut nor, mut col, mut uv) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
	let mut own: Vec<(String, Vec<f32>)> = Vec::new();
	let mut faces: Vec<Vec<u32>> = Vec::new();
	let mut edges: Vec<[u32; 2]> = Vec::new();
	for e in &el {
		ensure!(e.count <= b.len() * 2, "the file ends too early");
		if e.name == "vertex" {
			let at = |n: &[&str]| e.props.iter().position(|p| n.contains(&p.name.as_str()));
			let ids = [at(&["x"]), at(&["y"]), at(&["z"]), at(&["nx"]), at(&["ny"]), at(&["nz"]), at(&["red", "r", "diffuse_red"]), at(&["green", "g", "diffuse_green"]), at(&["blue", "b", "diffuse_blue"]), at(&["alpha", "a"]), at(&["s", "u", "texture_u"]), at(&["t", "v", "texture_v"])];
			ensure!(ids[..3].iter().all(|i| i.is_some()), "the vertices have no position");
			let rest: Vec<usize> = (0..e.props.len()).filter(|i| !ids.contains(&Some(*i)) && e.props[*i].list.is_none()).collect();
			own = rest.iter().map(|i| (e.props[*i].name.clone(), Vec::with_capacity(e.count))).collect();
			let mut row = vec![0.0; e.props.len()];
			for _ in 0..e.count {
				for (r, p) in row.iter_mut().zip(&e.props) {
					if let Some(n) = p.list {
						for _ in 0..src.next(n)? as usize {
							src.next(p.ty)?;
						}
					} else {
						*r = src.next(p.ty)?;
					}
				}
				let g = |i: usize| ids[i].map(|i| row[i] as f32);
				pos.push(sp.to_ours(Vec3::new(g(0).unwrap(), g(1).unwrap(), g(2).unwrap())));
				if let (Some(x), Some(y), Some(z)) = (g(3), g(4), g(5)) {
					nor.push(sp.turn(Vec3::new(x, y, z)));
				}
				if let (Some(r), Some(gr), Some(bl)) = (g(6), g(7), g(8)) {
					let k = if matches!(e.props[ids[6].unwrap()].ty, Ty::F32 | Ty::F64) { 1.0 } else { 255.0 };
					let lin = |v: f32| {
						let v = v / k;
						if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
					};
					col.push(Vec4::new(lin(r), lin(gr), lin(bl), g(9).map_or(1.0, |a| a / k)));
				}
				if let (Some(s), Some(t)) = (g(10), g(11)) {
					uv.push(Vec2::new(s, t));
				}
				for (o, i) in own.iter_mut().zip(&rest) {
					o.1.push(row[*i] as f32);
				}
			}
		} else {
			for _ in 0..e.count {
				let mut pair = [None; 2];
				for p in &e.props {
					if let Some(n) = p.list {
						let n = src.next(n)? as usize;
						ensure!(n < 1 << 24, "a face with {n} corners");
						let l: Vec<u32> = (0..n).map(|_| src.next(p.ty).map(|v| v as u32)).collect::<Result<_>>()?;
						if e.name == "face" && p.name.starts_with("vertex_ind") {
							faces.push(l);
						}
					} else {
						let v = src.next(p.ty)?;
						match p.name.as_str() {
							"vertex1" => pair[0] = Some(v as u32),
							"vertex2" => pair[1] = Some(v as u32),
							_ => {}
						}
					}
				}
				if let ("edge", [Some(a), Some(b)]) = (e.name.as_str(), pair) {
					edges.push([a, b]);
				}
			}
		}
	}
	let n = pos.len() as u32;
	ensure!(faces.iter().flatten().chain(edges.iter().flatten()).all(|i| *i < n), "a face points to a vertex that is not there");
	faces.retain(|f| f.len() > 2);
	// a file with texture coordinates repeats the points of its seams; the coordinates move to the corners and the points become one again
	let face_uv: Vec<Vec2> = if uv.is_empty() { Vec::new() } else { faces.iter().flatten().map(|v| uv[*v as usize]).collect() };
	let face_nor: Vec<Vec3> = if nor.is_empty() { Vec::new() } else { faces.iter().flatten().map(|v| nor[*v as usize]).collect() };
	if merge && !uv.is_empty() {
		let bit = |f: f32| (f + 0.0).to_bits();
		let (map, first) = same_points(pos.len(), |i| {
			let mut h = rustc_hash::FxHasher::default();
			own.iter().for_each(|o| h.write_u32(bit(o.1[i])));
			col.get(i).into_iter().for_each(|c: &Vec4| c.to_array().iter().for_each(|f| h.write_u32(bit(*f))));
			(pos[i].to_array().map(bit), h.finish())
		});
		if first.len() < pos.len() {
			let pick = |i: &u32| *i as usize;
			pos = first.iter().map(|i| pos[pick(i)]).collect();
			if !col.is_empty() {
				col = first.iter().map(|i| col[pick(i)]).collect();
			}
			own.iter_mut().for_each(|o| o.1 = first.iter().map(|i| o.1[pick(i)]).collect());
			faces.iter_mut().flatten().chain(edges.iter_mut().flatten()).for_each(|v| *v = map[*v as usize]);
		}
	}
	let mut m = Mesh::from_faces(name, pos, &faces);
	if !edges.is_empty() {
		m.rebuild_edges(&edges);
	}
	if !col.is_empty() {
		m.set_attr(attr::COLOR, Domain::Vertex, AttrData::Vec4(col.into()));
		m.active_color = attr::COLOR.into();
	}
	if !face_uv.is_empty() && face_uv.len() == m.corners() {
		m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(face_uv.into()));
		m.active_uv = attr::UV.into();
	}
	for (n, v) in own {
		m.set_attr(&n, Domain::Vertex, AttrData::F32(v.into()));
	}
	if !face_nor.is_empty() {
		crate::common::normals_to_edges(&mut m, face_nor);
	}
	Ok(m)
}

pub fn write(l: &[Body], sp: &Space, ascii: bool) -> Vec<u8> {
	let color = l.iter().any(|b| b.mesh.attrs.contains_key(attr::COLOR));
	let mapped = l.iter().any(|b| b.mesh.uvs().is_some_and(|u| u.len() == b.mesh.corners()));
	// a point has one texture coordinate here: points on a seam are written once for every side
	let split: Vec<(Vec<u32>, Vec<u32>, Vec<Vec2>)> = l.iter().map(|b| {
		let (n, m) = (b.mesh.verts(), &b.mesh);
		let Some(u) = m.uvs().filter(|u| u.len() == m.corners()) else { return (m.corner_verts.to_vec(), (0..n as u32).collect(), vec![Vec2::ZERO; n]) };
		let (map, first) = same_points(m.corners(), |c| [m.corner_verts[c], (u[c].x + 0.0).to_bits(), (u[c].y + 0.0).to_bits()]);
		let mut from: Vec<u32> = first.iter().map(|c| m.corner_verts[*c as usize]).collect();
		let mut uv: Vec<Vec2> = first.iter().map(|c| u[*c as usize]).collect();
		// loose points
		let mut seen = vec![false; n];
		from.iter().for_each(|v| seen[*v as usize] = true);
		for v in (0..n).filter(|v| !seen[*v]) {
			from.push(v as u32);
			uv.push(Vec2::ZERO);
		}
		(map, from, uv)
	}).collect();
	let verts: usize = split.iter().map(|s| s.1.len()).sum();
	let wide = l.iter().any(|b| (0..b.mesh.faces()).any(|f| b.mesh.face_range(f).len() > 255));
	let faces: usize = l.iter().map(|b| b.mesh.faces()).sum();
	let mut h = format!("ply\nformat {} 1.0\ncomment Rust3D\nelement vertex {verts}\n", if ascii { "ascii" } else { "binary_little_endian" });
	for p in ["x", "y", "z", "nx", "ny", "nz"] {
		let _ = writeln!(h, "property float {p}");
	}
	if mapped {
		h.push_str("property float s\nproperty float t\n");
	}
	if color {
		for p in ["red", "green", "blue", "alpha"] {
			let _ = writeln!(h, "property uchar {p}");
		}
	}
	let _ = write!(h, "element face {faces}\nproperty list {} uint vertex_indices\nend_header\n", if wide { "uint" } else { "uchar" });
	let mut out = h.into_bytes();
	for (b, (_, from, uv)) in l.iter().zip(&split) {
		let turn = b.matrix.inverse().transpose();
		let mut n = vec![Vec3::ZERO; b.mesh.verts()];
		for (c, v) in b.mesh.corner_verts.iter().enumerate() {
			n[*v as usize] += b.normals[c];
		}
		let mut tint = vec![Vec4::ONE; b.mesh.verts()];
		if let Some(a) = b.mesh.attrs.get(attr::COLOR) {
			match a.domain {
				Domain::Vertex => tint.iter_mut().enumerate().for_each(|(i, t)| *t = a.data.get4(i)),
				Domain::Corner => b.mesh.corner_verts.iter().enumerate().for_each(|(c, v)| tint[*v as usize] = a.data.get4(c)),
				_ => {}
			}
		}
		for (i, uv) in from.iter().map(|v| *v as usize).zip(uv) {
			let p = sp.to_file(b.matrix.transform_point3(b.mesh.positions[i]));
			let n = sp.back(turn.transform_vector3(n[i]).normalize_or_zero());
			let enc = |v: f32| {
				let v = v.clamp(0.0, 1.0);
				((if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0 + 0.5) as u8
			};
			let c = [enc(tint[i].x), enc(tint[i].y), enc(tint[i].z), (tint[i].w.clamp(0.0, 1.0) * 255.0 + 0.5) as u8];
			if ascii {
				let mut s = format!("{} {} {} {} {} {}", p.x, p.y, p.z, n.x, n.y, n.z);
				if mapped {
					let _ = write!(s, " {} {}", uv.x, uv.y);
				}
				if color {
					let _ = write!(s, " {} {} {} {}", c[0], c[1], c[2], c[3]);
				}
				out.extend_from_slice(s.as_bytes());
				out.push(b'\n');
			} else {
				for v in [p, n] {
					v.to_array().iter().for_each(|f| out.extend_from_slice(&f.to_le_bytes()));
				}
				if mapped {
					uv.to_array().iter().for_each(|f| out.extend_from_slice(&f.to_le_bytes()));
				}
				if color {
					out.extend_from_slice(&c);
				}
			}
		}
	}
	let mut base = 0u32;
	for (b, (corner, from, _)) in l.iter().zip(&split) {
		let flip = crate::common::flipped(&b.matrix);
		let mut put = |f: &mut Vec<u32>| {
			if flip {
				f.reverse();
			}
			if ascii {
				let s: Vec<String> = std::iter::once(f.len().to_string()).chain(f.iter().map(|v| v.to_string())).collect();
				out.extend_from_slice(s.join(" ").as_bytes());
				out.push(b'\n');
			} else {
				if wide { out.extend_from_slice(&(f.len() as u32).to_le_bytes()) } else { out.push(f.len() as u8) }
				f.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
			}
		};
		for f in 0..b.mesh.faces() {
			let mut v: Vec<u32> = corner[b.mesh.face_range(f)].iter().map(|v| v + base).collect();
			put(&mut v);
		}
		base += from.len() as u32;
	}
	out
}
