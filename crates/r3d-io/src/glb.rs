//! Raw access to the data of a glTF file, binary or not.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};

pub struct Glb {
	pub json: Json,
	pub bin: Vec<u8>,
	pub dir: PathBuf,
}

/// Where the elements of an accessor are.
struct View {
	at: usize,
	stride: usize,
	count: usize,
	comps: usize,
	kind: u64,
	normalized: bool,
}
fn size(kind: u64) -> usize {
	match kind {
		5120 | 5121 => 1,
		5122 | 5123 => 2,
		_ => 4,
	}
}

impl Glb {
	pub fn open(p: &Path) -> Result<Glb> {
		let b = std::fs::read(p).with_context(|| p.display().to_string())?;
		let r = if b.starts_with(b"glTF") { Self::parse(b) } else { Self::text(&b, p.parent().unwrap_or(Path::new("."))) };
		let mut r = r.with_context(|| p.display().to_string())?;
		r.dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
		Ok(r)
	}
	/// The JSON form: its buffers are files beside it or written into it. They end up in one piece here.
	fn text(b: &[u8], dir: &Path) -> Result<Glb> {
		let mut json: Json = serde_json::from_slice(b).context("not a glTF file")?;
		let (mut bin, mut at) = (Vec::new(), Vec::new());
		for b in json["buffers"].as_array().into_iter().flatten() {
			at.push(bin.len());
			bin.extend(uri(b["uri"].as_str().context("a buffer without data")?, dir)?);
			bin.resize(bin.len().next_multiple_of(16), 0);
		}
		for v in json["bufferViews"].as_array_mut().into_iter().flatten() {
			let k = at.get(v["buffer"].as_u64().unwrap_or(0) as usize).context("no such buffer")?;
			v["byteOffset"] = (v["byteOffset"].as_u64().unwrap_or(0) + *k as u64).into();
		}
		Ok(Glb { json, bin, dir: dir.into() })
	}
	/// Bytes of a buffer view, a picture usually.
	pub fn bytes(&self, view: usize) -> Result<&[u8]> {
		let v = self.json["bufferViews"].get(view).context("no buffer view")?;
		let a = v["byteOffset"].as_u64().unwrap_or(0) as usize;
		self.bin.get(a..a + v["byteLength"].as_u64().unwrap_or(0) as usize).context("a buffer view ends outside the file")
	}
	/// Encoded picture and its place, if it is a file.
	pub fn image(&self, i: usize) -> Result<(Vec<u8>, String)> {
		let m = self.json["images"].get(i).with_context(|| format!("no image {i}"))?;
		if let Some(v) = m["bufferView"].as_u64() {
			return Ok((self.bytes(v as usize)?.to_vec(), String::new()));
		}
		let u = m["uri"].as_str().context("an image without data")?;
		Ok((uri(u, &self.dir)?, if u.starts_with("data:") { String::new() } else { self.dir.join(percent(u)).display().to_string() }))
	}
	pub fn parse(mut b: Vec<u8>) -> Result<Glb> {
		let u = |b: &[u8], i: usize| b.get(i..i + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize).context("the file ends too early");
		ensure!(b.starts_with(b"glTF"), "not a GLB file");
		let n = u(&b, 12)?;
		let json = serde_json::from_slice(b.get(20..20 + n).context("the file ends too early")?)?;
		let at = 20 + n;
		let bin = if b.len() > at + 8 {
			let m = u(&b, at)?;
			ensure!(b.len() >= at + 8 + m, "the file ends too early");
			b.truncate(at + 8 + m);
			b.drain(..at + 8);
			b
		} else {
			Vec::new()
		};
		Ok(Glb { json, bin, dir: PathBuf::new() })
	}
	fn view(&self, i: usize) -> Result<View> {
		let a = self.json["accessors"].get(i).with_context(|| format!("no accessor {i}"))?;
		let v = self.json["bufferViews"].get(a["bufferView"].as_u64().context("accessor without data")? as usize).context("no buffer view")?;
		if v["extensions"].get("EXT_meshopt_compression").is_some() {
			bail!("the file is packed with meshopt; export it without compression");
		}
		let comps = match a["type"].as_str().unwrap_or("") {
			"SCALAR" => 1,
			"VEC2" => 2,
			"VEC3" => 3,
			"VEC4" | "MAT2" => 4,
			"MAT3" => 9,
			"MAT4" => 16,
			t => bail!("accessor type {t}"),
		};
		let kind = a["componentType"].as_u64().unwrap_or(0);
		let n = |j: &Json, k: &str| j[k].as_u64().unwrap_or(0) as usize;
		let r = View { at: n(v, "byteOffset") + n(a, "byteOffset"), stride: v["byteStride"].as_u64().map(|s| s as usize).unwrap_or(comps * size(kind)), count: n(a, "count"), comps, kind, normalized: a["normalized"].as_bool().unwrap_or(false) };
		ensure!(r.count == 0 || r.at + r.stride * (r.count - 1) + r.comps * size(kind) <= self.bin.len(), "accessor {i} points outside the file");
		Ok(r)
	}
	fn each(&self, v: &View, mut f: impl FnMut(&[u8])) {
		let s = size(v.kind);
		for i in 0..v.count {
			for c in 0..v.comps {
				let o = v.at + i * v.stride + c * s;
				f(&self.bin[o..o + s]);
			}
		}
	}
	/// All numbers of an accessor in a row, and how many belong to one element.
	pub fn floats(&self, i: usize) -> Result<(Vec<f32>, usize)> {
		let a = &self.json["accessors"][i];
		let Some(s) = a.get("sparse") else { return self.dense(i) };
		// only some elements are written; the others come from the view beside it, or are zero
		let comps = match a["type"].as_str().unwrap_or("") { "SCALAR" => 1, "VEC2" => 2, "VEC3" => 3, "VEC4" => 4, "MAT4" => 16, t => bail!("sparse accessor of type {t}") };
		let n = a["count"].as_u64().unwrap_or(0) as usize;
		let mut out = if a.get("bufferView").is_some() { self.dense(i)?.0 } else { vec![0.0; n * comps] };
		let m = s["count"].as_u64().unwrap_or(0);
		let part = |j: &Json, kind: &Json, ty: &str| -> Result<Glb> {
			let t = serde_json::json!({ "accessors": [{ "bufferView": 0, "byteOffset": j["byteOffset"].as_u64().unwrap_or(0), "componentType": kind, "count": m, "type": ty, "normalized": a["normalized"].as_bool().unwrap_or(false) }], "bufferViews": [{ "byteLength": 0 }] });
			let b = self.bytes(j["bufferView"].as_u64().context("sparse accessor without data")? as usize)?;
			Ok(Glb { json: t, bin: b.to_vec(), dir: PathBuf::new() })
		};
		let at = part(&s["indices"], &s["indices"]["componentType"], "SCALAR")?.indices(0)?;
		let v = part(&s["values"], &a["componentType"], a["type"].as_str().unwrap_or(""))?.dense(0)?.0;
		for (k, i) in at.iter().enumerate() {
			let i = *i as usize;
			ensure!(i < n, "sparse accessor {i} points outside");
			out[i * comps..(i + 1) * comps].copy_from_slice(&v[k * comps..(k + 1) * comps]);
		}
		Ok((out, comps))
	}
	fn dense(&self, i: usize) -> Result<(Vec<f32>, usize)> {
		let v = self.view(i)?;
		let mut out = Vec::with_capacity(v.count * v.comps);
		let k = |m: f32| if v.normalized { 1.0 / m } else { 1.0 };
		self.each(&v, |b| {
			out.push(match v.kind {
				5120 => (b[0] as i8 as f32 * k(127.0)).max(if v.normalized { -1.0 } else { f32::MIN }),
				5121 => b[0] as f32 * k(255.0),
				5122 => (i16::from_le_bytes([b[0], b[1]]) as f32 * k(32767.0)).max(if v.normalized { -1.0 } else { f32::MIN }),
				5123 => u16::from_le_bytes([b[0], b[1]]) as f32 * k(65535.0),
				5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
				_ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
			})
		});
		Ok((out, v.comps))
	}
	pub fn indices(&self, i: usize) -> Result<Vec<u32>> {
		let v = self.view(i)?;
		let mut out = Vec::with_capacity(v.count);
		self.each(&v, |b| {
			out.push(match b.len() {
				1 => b[0] as u32,
				2 => u16::from_le_bytes([b[0], b[1]]) as u32,
				_ => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
			})
		});
		Ok(out)
	}
	pub fn vec3s(&self, i: usize) -> Result<Vec<glam::Vec3>> {
		let (f, n) = self.floats(i)?;
		ensure!(n == 3, "accessor {i} has {n} numbers per element, not 3");
		Ok(f.as_chunks::<3>().0.iter().map(|v| glam::Vec3::from_array(*v)).collect())
	}
	pub fn vec2s(&self, i: usize) -> Result<Vec<glam::Vec2>> {
		let (f, n) = self.floats(i)?;
		ensure!(n == 2, "accessor {i} has {n} numbers per element, not 2");
		Ok(f.as_chunks::<2>().0.iter().map(|v| glam::Vec2::from_array(*v)).collect())
	}
}

fn percent(u: &str) -> String {
	let b = u.as_bytes();
	let (mut out, mut i) = (Vec::new(), 0);
	while i < b.len() {
		if b[i] == b'%'
			&& let Some(x) = u.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
		{
			out.push(x);
			i += 3;
		} else {
			out.push(b[i]);
			i += 1;
		}
	}
	String::from_utf8_lossy(&out).into_owned()
}
fn uri(u: &str, dir: &Path) -> Result<Vec<u8>> {
	if let Some(d) = u.strip_prefix("data:") {
		let (_, d) = d.split_once(";base64,").context("only base64 data is supported")?;
		return base64(d.as_bytes());
	}
	ensure!(!u.contains("://"), "{u}: files on the net are not loaded");
	let p = dir.join(percent(u));
	std::fs::read(&p).with_context(|| p.display().to_string())
}
fn base64(b: &[u8]) -> Result<Vec<u8>> {
	let (mut out, mut acc, mut n) = (Vec::with_capacity(b.len() * 3 / 4), 0u32, 0);
	for c in b {
		let v = match c {
			b'A'..=b'Z' => c - b'A',
			b'a'..=b'z' => c - b'a' + 26,
			b'0'..=b'9' => c - b'0' + 52,
			b'+' | b'-' => 62,
			b'/' | b'_' => 63,
			b'=' | b'\r' | b'\n' => continue,
			_ => bail!("broken base64 data"),
		};
		acc = acc << 6 | v as u32;
		n += 6;
		if n >= 8 {
			n -= 8;
			out.push((acc >> n) as u8);
		}
	}
	Ok(out)
}
