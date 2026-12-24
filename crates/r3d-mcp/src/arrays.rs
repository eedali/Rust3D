//! Big meshes in and out as NumPy files (.npy): a million vertices as text would take longer than the work on them.
use anyhow::{Context, Result, anyhow, bail};
use r3d_core::{AttrData, Attribute, Domain, Mesh, Registry, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use std::path::Path;

/// Numbers of an array with one or two dimensions.
pub struct Array {
	pub rows: usize,
	pub cols: usize,
	pub whole: bool,
	pub v: Vec<f64>,
}
pub fn read(p: &Path) -> Result<Array> {
	let b = std::fs::read(p).with_context(|| p.display().to_string())?;
	let bad = || anyhow!("{} is no NumPy array", p.display());
	if b.len() < 12 || &b[..6] != b"\x93NUMPY" {
		return Err(bad());
	}
	let (at, n) = if b[6] == 1 { (10, u16::from_le_bytes([b[8], b[9]]) as usize) } else { (12, u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize) };
	let head = std::str::from_utf8(b.get(at..at + n).ok_or_else(bad)?)?;
	let after = |k: &str| head.split_once(k).and_then(|h| h.1.split_once(':')).map(|h| h.1.trim());
	let kind = after("'descr'").and_then(|h| h.split('\'').nth(1)).ok_or_else(bad)?;
	if after("'fortran_order'").is_some_and(|h| h.starts_with("True")) {
		bail!("{}: save it with np.ascontiguousarray", p.display());
	}
	let shape: Vec<usize> = after("'shape'").and_then(|h| h.split_once('(')).and_then(|h| h.1.split_once(')')).ok_or_else(bad)?.0.split(',').filter_map(|s| s.trim().parse().ok()).collect();
	let d = &b[at + n..];
	macro_rules! nums {
		($t:ty, $n:literal) => {
			d.chunks_exact($n).map(|c| <$t>::from_le_bytes(c.try_into().unwrap()) as f64).collect()
		};
	}
	let v: Vec<f64> = match kind.trim_start_matches(['<', '|', '=']) {
		"f4" => nums!(f32, 4),
		"f8" => nums!(f64, 8),
		"i4" => nums!(i32, 4),
		"u4" => nums!(u32, 4),
		"i8" => nums!(i64, 8),
		"u8" => nums!(u64, 8),
		"i2" => nums!(i16, 2),
		"u2" => nums!(u16, 2),
		"u1" | "b1" => d.iter().map(|x| *x as f64).collect(),
		"i1" => d.iter().map(|x| *x as i8 as f64).collect(),
		k => bail!("{}: numbers of type {k} are not known; use float32 or int32", p.display()),
	};
	let rows = shape.first().copied().unwrap_or(1);
	let cols = shape.get(1..).map_or(1, |s| s.iter().product::<usize>());
	if v.len() < rows * cols {
		return Err(bad());
	}
	Ok(Array { rows, cols, whole: !kind.contains('f'), v })
}
fn write(p: &Path, kind: &str, shape: &str, data: &[u8]) -> Result<()> {
	let mut h = format!("{{'descr': '{kind}', 'fortran_order': False, 'shape': {shape}, }}");
	while !(h.len() + 11).is_multiple_of(64) {
		h.push(' ');
	}
	h.push('\n');
	let mut b = b"\x93NUMPY\x01\x00".to_vec();
	b.extend((h.len() as u16).to_le_bytes());
	b.extend(h.as_bytes());
	b.extend(data);
	std::fs::write(p, b).with_context(|| p.display().to_string())
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct FromArg {
	/// Object name; created when it does not exist
	object: String,
	/// .npy file with vertices x 3
	positions: String,
	/// .npy file: faces x corners (all triangles or all quads), or all corners in a row together with `face_offsets`
	faces: String,
	/// .npy file with faces + 1 numbers: where each face begins in `faces`
	face_offsets: String,
	/// .npy file with edges x 2: edges without a face
	edges: String,
	/// {"UVMap": {"domain": "corner", "file": "uv.npy"}}; one column is a number, two a UV, three a vector, four a colour
	attributes: BTreeMap<String, Json>,
	/// Smooth shading
	smooth: bool,
	/// Place of a new object
	location: [f32; 3],
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ToArg {
	/// Mesh object; empty: the active one
	object: String,
	/// Folder for the files
	folder: String,
	/// After modifiers and animation
	evaluated: bool,
	/// Points where they are in the scene, not in the object
	world: bool,
}
/// The mesh of an object, as made or as shown.
pub fn mesh_of(x: &mut Session, object: &str, evaluated: bool) -> Result<Mesh> {
	let o = x.object(object)?;
	if evaluated {
		let doc = x.doc.clone();
		let t = doc.active_scene().frame;
		let e = x.ext::<r3d_render::Studio>().eval.clone();
		let d = e.at(&doc, t);
		let w = r3d_eval::World::new(&d);
		return e.geometry(&d, &w, o, &r3d_eval::Options { time: t, render: false, aspect: 1.0, camera: r3d_core::Id::NONE }).and_then(|g| g.mesh.clone()).context("nothing is left after the modifiers");
	}
	Ok(x.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).and_then(|m| x.doc.meshes.get(m)).context("not a mesh object")?.clone())
}
fn attribute(a: &Array, domain: Domain) -> Attribute {
	let v = |r: usize, c: usize| a.v[r * a.cols + c] as f32;
	let n = a.rows;
	let data = match a.cols {
		1 if a.whole => AttrData::I32(a.v.iter().map(|x| *x as i32).collect::<Vec<_>>().into()),
		1 => AttrData::F32(a.v.iter().map(|x| *x as f32).collect::<Vec<_>>().into()),
		2 => AttrData::Vec2((0..n).map(|i| glam::Vec2::new(v(i, 0), v(i, 1))).collect::<Vec<_>>().into()),
		3 => AttrData::Vec3((0..n).map(|i| glam::Vec3::new(v(i, 0), v(i, 1), v(i, 2))).collect::<Vec<_>>().into()),
		_ => AttrData::Vec4((0..n).map(|i| glam::Vec4::new(v(i, 0), v(i, 1), v(i, 2), v(i, 3))).collect::<Vec<_>>().into()),
	};
	Attribute { domain, data }
}
pub fn register(r: &mut Registry) {
	r.add::<FromArg, _, _>("mesh.from_arrays", "Mesh from Arrays", "Create or replace a mesh from NumPy files; for big meshes this is much faster than numbers as text.", |s, a| {
		let file = |s: &Session, n: &str| read(&s.abs_path(n));
		let p = file(s, &a.positions)?;
		if p.cols != 3 {
			bail!("positions need three columns, not {}", p.cols);
		}
		let pos: Vec<glam::Vec3> = p.v.as_chunks::<3>().0.iter().map(|c| glam::Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32)).collect();
		let mut m = Mesh { name: a.object.clone(), ..Default::default() };
		m.positions = pos.into();
		let n = m.positions.len();
		if !a.faces.is_empty() {
			let f = file(s, &a.faces)?;
			if let Some(b) = f.v.iter().find(|v| **v < 0.0 || **v >= n as f64) {
				bail!("a face uses vertex {b}, there are {n}");
			}
			m.corner_verts = f.v.iter().map(|v| *v as u32).collect::<Vec<_>>().into();
			m.face_offsets = if a.face_offsets.is_empty() { (0..=f.rows).map(|i| (i * f.cols) as u32).collect::<Vec<_>>().into() } else { file(s, &a.face_offsets)?.v.iter().map(|v| *v as u32).collect::<Vec<_>>().into() };
			if m.face_offsets.last().is_none_or(|l| *l as usize != m.corner_verts.len()) || m.face_offsets.windows(2).any(|w| w[1] < w[0] + 3) {
				bail!("face_offsets must start at 0, end at the number of corners and leave at least 3 for each face");
			}
		}
		let loose: Vec<[u32; 2]> = if a.edges.is_empty() { Vec::new() } else { file(s, &a.edges)?.v.as_chunks::<2>().0.iter().map(|c| [c[0] as u32, c[1] as u32]).collect() };
		m.rebuild_edges(&loose);
		for (k, v) in &a.attributes {
			let domain: Domain = serde_json::from_value(v.get("domain").cloned().unwrap_or("vertex".into())).context("domain: vertex, edge, face or corner")?;
			let d = file(s, v["file"].as_str().context("an attribute needs a file")?)?;
			if d.rows != m.domain_len(domain) {
				bail!("attribute '{k}' has {} values, the mesh needs {}", d.rows, m.domain_len(domain));
			}
			m.attrs.insert(k.clone(), attribute(&d, domain));
		}
		r3d_core::commands::put_mesh(s, &a.object, m, a.smooth, a.location.into())
	});
	r.add::<ToArg, _, _>("mesh.to_arrays", "Mesh to Arrays", "Write a mesh as NumPy files: positions, faces (all corners in a row), face_offsets, edges and every attribute.", |s, a| {
		let mut m = mesh_of(s, &a.object, a.evaluated)?;
		if a.world {
			let w = s.doc.world_matrix(s.object(&a.object)?);
			m.positions = m.positions.iter().map(|p| w.transform_point3(*p)).collect::<Vec<_>>().into();
		}
		let dir = s.abs_path(&a.folder);
		std::fs::create_dir_all(&dir)?;
		let mut out = Map::new();
		let mut put = |n: &str, kind: &str, cols: usize, rows: usize, d: &[u8]| -> Result<()> {
			let p = dir.join(format!("{}.npy", n.replace(|c: char| !c.is_alphanumeric() && c != '_', "_")));
			write(&p, kind, &if cols == 1 { format!("({rows},)") } else { format!("({rows}, {cols})") }, d)?;
			out.insert(n.into(), json!(p));
			Ok(())
		};
		let flat = |l: &[u32]| l.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
		let floats = |l: &mut dyn Iterator<Item = f32>| l.flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
		put("positions", "<f4", 3, m.verts(), &floats(&mut m.positions.iter().flat_map(|p| p.to_array())))?;
		put("faces", "<u4", 1, m.corners(), &flat(&m.corner_verts))?;
		put("face_offsets", "<u4", 1, m.face_offsets.len(), &flat(&m.face_offsets))?;
		put("edges", "<u4", 2, m.edges.len(), &flat(m.edges.as_flattened()))?;
		for (k, v) in &m.attrs {
			let n = v.data.len();
			match &v.data {
				AttrData::Bool(b) => put(k, "|u1", 1, n, b)?,
				AttrData::I32(b) => put(k, "<i4", 1, n, &b.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>())?,
				AttrData::F32(b) => put(k, "<f4", 1, n, &floats(&mut b.iter().copied()))?,
				AttrData::Vec2(b) => put(k, "<f4", 2, n, &floats(&mut b.iter().flat_map(|p| p.to_array())))?,
				AttrData::Vec3(b) => put(k, "<f4", 3, n, &floats(&mut b.iter().flat_map(|p| p.to_array())))?,
				AttrData::Vec4(b) => put(k, "<f4", 4, n, &floats(&mut b.iter().flat_map(|p| p.to_array())))?,
			}
		}
		Ok(Json::Object(out))
	})
	.no_undo();
}
