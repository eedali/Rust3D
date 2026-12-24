//! The `.r3d` project file: every distinct array once, compressed on all cores, plus the document as JSON.
//!
//! `R3DFILE1` | u64 offset of the manifest | blobs (zstd) | manifest (zstd JSON) | u64 manifest size
use crate::buf::{BlobStore, with_blobs};
use crate::{ColorSpace, Document, ImageSource, Pixels};
use anyhow::{Context, Result, bail};
use parking_lot::RwLock;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"R3DFILE1";
/// Raise when the meaning of a field changes, and teach `upgrade` the step.
pub const SCHEMA: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Manifest {
	schema: u32,
	app: String,
	/// offset, packed size, raw size
	blobs: Vec<(u64, u64, u64)>,
	// and `doc`, which is written and read without a tree of values in between: big scenes would not fit into memory
}
#[derive(Deserialize)]
struct WithDoc<T> {
	doc: T,
}

fn upgrade(_doc: &mut Json, _from: u32) {}

pub fn to_bytes(doc: &Document) -> Result<Vec<u8>> {
	let mut d = doc.clone();
	// pixels that can be read again from their file stay there
	for i in d.images.ids() {
		let im = d.images.get(i).unwrap();
		if !im.packed && !im.dirty && !im.path.is_empty() && im.source != ImageSource::Generated && im.pixels != Pixels::None {
			d.images.get_mut(i).unwrap().pixels = Pixels::None;
		}
	}
	let (json, store) = with_blobs(BlobStore::default(), || serde_json::to_vec(&d));
	let json = json?;
	let packed: Vec<Vec<u8>> = store.blobs.par_iter().map(|b| zstd::bulk::compress(b, 1)).collect::<Result<_, _>>()?;
	let mut out = Vec::with_capacity(packed.iter().map(Vec::len).sum::<usize>() + 4096);
	out.extend_from_slice(MAGIC);
	out.extend_from_slice(&0u64.to_le_bytes());
	let mut table = Vec::with_capacity(packed.len());
	for (p, r) in packed.iter().zip(&store.blobs) {
		table.push((out.len() as u64, p.len() as u64, r.len() as u64));
		out.extend_from_slice(p);
	}
	let m = Manifest { schema: SCHEMA, app: format!("{} {}", crate::APP_NAME, crate::VERSION), blobs: table };
	let at = out.len() as u64;
	let mut m = serde_json::to_vec(&m)?;
	m.pop();
	m.extend_from_slice(b",\"doc\":");
	m.extend_from_slice(&json);
	m.push(b'}');
	let m = zstd::encode_all(&*m, 3)?;
	out.extend_from_slice(&m);
	out[8..16].copy_from_slice(&at.to_le_bytes());
	Ok(out)
}

pub fn from_bytes(b: &[u8]) -> Result<Document> {
	if b.len() < 16 || &b[..8] != MAGIC {
		bail!("not an .r3d project");
	}
	let at = u64::from_le_bytes(b[8..16].try_into().unwrap()) as usize;
	let text = zstd::decode_all(b.get(at..).context("the file is cut short")?).context("the file is damaged")?;
	let m: Manifest = serde_json::from_slice(&text)?;
	if m.schema > SCHEMA {
		bail!("made by a newer version ({})", m.app);
	}
	let blobs: Vec<Arc<Vec<u8>>> = m
		.blobs
		.par_iter()
		.map(|&(o, n, raw)| {
			let p = b.get(o as usize..(o + n) as usize).context("the file is cut short")?;
			Ok(Arc::new(zstd::bulk::decompress(p, raw as usize)?))
		})
		.collect::<Result<_>>()?;
	let (doc, _) = with_blobs(BlobStore::reading(blobs), || -> Result<Document> {
		if m.schema == SCHEMA {
			return Ok(serde_json::from_slice::<WithDoc<Document>>(&text)?.doc);
		}
		let mut j = serde_json::from_slice::<WithDoc<Json>>(&text)?.doc;
		(m.schema..SCHEMA).for_each(|s| upgrade(&mut j, s));
		Ok(Document::deserialize(j)?)
	});
	let doc = doc?;
	if doc.scenes.get(doc.scene).is_none() {
		bail!("the project has no scene");
	}
	Ok(doc)
}

/// Written beside the target and moved over it, so a crash never leaves half a project.
pub fn save(doc: &Document, path: &Path) -> Result<()> {
	let b = to_bytes(doc)?;
	if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d)?;
	}
	let tmp = path.with_extension("r3d.tmp");
	let mut f = std::fs::File::create(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
	f.write_all(&b)?;
	f.sync_all()?;
	drop(f);
	std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
}
/// Reads a picture file as an image of that colour space wants it: width, height, pixels.
pub type Loader = fn(&Path, ColorSpace) -> Result<(i32, i32, Pixels)>;
static LOADER: RwLock<Option<Loader>> = RwLock::new(None);
pub fn register_loader(l: Loader) {
	*LOADER.write() = Some(l);
}
/// Films and numbered pictures. Whoever can read films brings it.
#[derive(Clone, Copy)]
pub struct Reels {
	pub is_film: fn(&Path) -> bool,
	/// how many pictures a film has, or how many follow the numbered one that is given
	pub count: fn(&Path) -> Result<i32>,
	/// one of them, from 0
	pub frame: fn(&Path, i32, ColorSpace) -> Result<(i32, i32, Pixels)>,
}
static REELS: RwLock<Option<Reels>> = RwLock::new(None);
pub fn register_reels(r: Reels) {
	*REELS.write() = Some(r);
}
pub fn reels() -> Option<Reels> {
	*REELS.read()
}
/// Where a picture lies: `//` is the folder of the project.
pub fn place(d: &Document, p: &str) -> std::path::PathBuf {
	match (p.strip_prefix("//"), &d.dir) {
		(Some(r), Some(d)) => d.join(r),
		(Some(r), None) => r.into(),
		_ => p.into(),
	}
}
/// Read the pictures that lie beside the project. Returns those that cannot be read.
pub fn load_pictures(d: &mut Document) -> Vec<String> {
	let Some(read) = *LOADER.read() else { return Vec::new() };
	let l: Vec<_> = d.images.iter().filter(|(_, i)| i.pixels == Pixels::None && !i.path.is_empty() && matches!(i.source, ImageSource::File | ImageSource::Tiled)).map(|(id, i)| (id, i.path.clone(), i.color_space)).collect();
	let got: Vec<_> = l.par_iter().map(|(_, p, c)| read(&place(d, p), *c)).collect();
	let mut bad = Vec::new();
	for ((id, p, _), r) in l.into_iter().zip(got) {
		let i = d.images.get_mut(id).unwrap();
		match r {
			Ok((w, h, px)) => (i.width, i.height, i.pixels) = (w, h, px),
			Err(_) => bad.push(format!("{}: {p} is missing or no picture", i.name)),
		}
	}
	bad
}
/// A project with its pictures.
pub fn load(path: &Path) -> Result<Document> {
	let mut d = read(path)?;
	load_pictures(&mut d).iter().for_each(|p| log::warn!("{p}"));
	Ok(d)
}
/// A project without the pictures that lie beside it.
pub fn read(path: &Path) -> Result<Document> {
	let mut f = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
	let mut b = Vec::new();
	f.seek(SeekFrom::Start(0))?;
	f.read_to_end(&mut b)?;
	let mut d = from_bytes(&b).with_context(|| path.display().to_string())?;
	d.dir = path.parent().map(Into::into);
	Ok(d)
}

/// The whole document as readable JSON, arrays inline: for diffs, for reading by agents, for other tools.
pub fn to_json(doc: &Document) -> Result<Json> {
	Ok(serde_json::json!({ "schema": SCHEMA, "app": crate::APP_NAME, "doc": serde_json::to_value(doc)? }))
}
/// `to_json` into a file, without all of it in memory at once.
pub fn write_json(doc: &Document, path: &Path) -> Result<()> {
	#[derive(Serialize)]
	struct Whole<'a> {
		schema: u32,
		app: &'a str,
		doc: &'a Document,
	}
	let mut w = std::io::BufWriter::new(std::fs::File::create(path)?);
	serde_json::to_writer_pretty(&mut w, &Whole { schema: SCHEMA, app: crate::APP_NAME, doc })?;
	Ok(w.flush()?)
}
pub fn read_json(path: &Path) -> Result<Document> {
	Ok(serde_json::from_slice::<WithDoc<Document>>(&std::fs::read(path)?)?.doc)
}
pub fn from_json(j: Json) -> Result<Document> {
	let Json::Object(mut o) = j else { bail!("expected an object") };
	Ok(Document::deserialize(o.remove("doc").context("no 'doc'")?)?)
}
