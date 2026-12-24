//! The asset library: ready things to put into a scene. Some come with the program ([`Source`]), the others are `.r3d`
//! files in folders of the user, each with a small `.json` that tells what it is and a `.png` that shows it.
use crate::library::{self, item};
use crate::{DataKind, DataRef, Document, ImageSource, Pixels, Registry, Session, file};
use anyhow::{Context, Result, bail};
use parking_lot::RwLock;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Picture {
	File(PathBuf),
	/// one square of a sheet that comes with the program
	Part { sheet: &'static str, index: u32 },
}
#[derive(Clone, Debug, Default)]
pub struct Asset {
	/// `source/category/name`
	pub id: String,
	/// the folder of the user, or where in the program it comes from
	pub source: String,
	pub category: String,
	pub name: String,
	/// object, collection, material, node_group, world, action ...
	pub kind: String,
	pub description: String,
	pub tags: Vec<String>,
	pub picture: Option<Picture>,
	/// nothing for what comes with the program
	pub file: Option<PathBuf>,
	/// path in the file
	pub item: String,
}
impl Asset {
	pub fn new(source: &str, category: &str, name: &str, kind: &str) -> Asset {
		let id = [source, category, name].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
		Asset { id, source: source.into(), category: category.into(), name: name.into(), kind: kind.into(), ..Default::default() }
	}
	pub fn fits(&self, words: &str) -> bool {
		let t = format!("{} {} {} {}", self.id, self.kind, self.description, self.tags.join(" ")).to_lowercase();
		words.to_lowercase().split_whitespace().all(|w| t.contains(w))
	}
}
/// How an asset comes into the scene.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Place {
	/// Its id from asset.list, or its name when only one asset has it
	pub asset: String,
	/// Where an object is put; without it where the file has it
	pub location: Option<[f32; 3]>,
	/// Objects that get a material or a node group; empty = the selected ones
	pub objects: Vec<String>,
	/// Follow the file of the asset instead of copying it; see library.link
	pub link: bool,
}
/// Assets that come with the program.
pub struct Source {
	pub name: &'static str,
	pub list: fn() -> Vec<Asset>,
	pub add: fn(&mut Session, &Asset, &Place) -> Result<Json>,
	/// pictures side by side in one file: its name, the bytes, the width of a square
	pub sheet: Option<(&'static str, &'static [u8], u32)>,
}
static SOURCES: RwLock<Vec<Source>> = RwLock::new(Vec::new());
pub fn register_source(s: Source) {
	let mut l = SOURCES.write();
	l.retain(|x| x.name != s.name);
	l.push(s);
}
/// Picture of a thing on a sheet whose squares are named line by line.
pub fn square(sheet: &'static str, names: &str, name: &str) -> Option<Picture> {
	names.lines().position(|l| l.trim_end() == name).map(|i| Picture::Part { sheet, index: i as u32 })
}
pub fn sheet(name: &str) -> Option<(&'static [u8], u32)> {
	SOURCES.read().iter().filter_map(|s| s.sheet).find(|s| s.0 == name).map(|s| (s.1, s.2))
}
/// Makes the picture of a thing in a project of its own. The renderer brings it.
pub type Painter = fn(&mut Session, &Document, DataRef, &Path) -> Result<()>;
static PAINTER: RwLock<Option<Painter>> = RwLock::new(None);
pub fn register_painter(p: Painter) {
	*PAINTER.write() = Some(p);
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Card {
	/// path of the thing in the file
	item: String,
	description: String,
	#[serde(skip_serializing_if = "Vec::is_empty")]
	tags: Vec<String>,
}
/// Name and place of the folders: the one of this program first, then those that were added.
pub fn folders() -> Vec<(String, PathBuf)> {
	let Some(d) = crate::data_dir() else { return Vec::new() };
	let more: Vec<PathBuf> = std::fs::read(d.join("libraries.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
	let mut out = vec![("My Library".to_string(), d.join("library"))];
	for p in more {
		let n = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
		out.push((crate::rename::unique(&n, |n| out.iter().any(|o| o.0 == n)), p));
	}
	out
}
fn read(p: &Path, source: &str, category: &str) -> Option<Asset> {
	let name = p.file_stem()?.to_string_lossy().into_owned();
	let c: Card = std::fs::read(p.with_extension("json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
	let kind = c.item.split('/').next().and_then(DataKind::from_root).map_or("project".into(), |k| serde_json::to_value(k).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default());
	let pic = p.with_extension("png");
	Some(Asset { description: c.description, tags: c.tags, picture: pic.is_file().then_some(Picture::File(pic)), file: Some(p.into()), item: c.item, ..Asset::new(source, category, &name, &kind) })
}
fn scan(dir: &Path, source: &str, category: &str, depth: u32, out: &mut Vec<Asset>) {
	let mut l: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
	l.sort();
	for p in l {
		if p.is_dir() && depth < 6 {
			let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
			let c = if category.is_empty() { n } else { format!("{category}/{n}") };
			scan(&p, source, &c, depth + 1, out);
		} else if p.extension().is_some_and(|e| e == "r3d") {
			out.extend(read(&p, source, category));
		}
	}
}
/// Everything there is.
pub fn all() -> Vec<Asset> {
	let mut out = Vec::new();
	for (n, d) in folders() {
		scan(&d, &n, "", 0, &mut out);
	}
	let l: Vec<_> = SOURCES.read().iter().map(|s| s.list).collect();
	l.into_iter().for_each(|f| out.extend(f()));
	out
}
pub fn find(name: &str) -> Result<Asset> {
	let mut l = all();
	if let Some(i) = l.iter().position(|a| a.id == name) {
		return Ok(l.swap_remove(i));
	}
	let same = |a: &Asset| a.name.eq_ignore_ascii_case(name) || a.id.eq_ignore_ascii_case(name);
	let hits: Vec<&Asset> = l.iter().filter(|a| same(a)).collect();
	match hits[..] {
		[a] => Ok(a.clone()),
		[] => {
			let near: Vec<&str> = l.iter().filter(|a| a.fits(name)).take(6).map(|a| a.id.as_str()).collect();
			bail!("no asset '{name}'{}", if near.is_empty() { "; asset.list shows them".into() } else { format!("; did you mean {}?", near.join(", ")) })
		}
		_ => bail!("several assets are called '{name}': {}", hits.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", ")),
	}
}
/// Put an asset into the scene.
pub fn add(s: &mut Session, p: &Place) -> Result<Json> {
	let a = find(&p.asset)?;
	let Some(f) = &a.file else {
		let add = SOURCES.read().iter().find(|x| x.name == a.source).map(|x| x.add).context("this asset has no source")?;
		return add(s, &a, p);
	};
	let f = f.to_string_lossy().into_owned();
	if a.item.is_empty() {
		return s.run("file.append", json!({ "path": f }));
	}
	let (r, objects) = library::take(&mut s.doc, &f, &a.item, p.link)?;
	library::put(s, r, objects, p.location, &p.objects, p.link)
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct List {
	/// Words to look for in names, categories, tags and descriptions
	search: String,
	/// object, collection, material, node_group, world, action ...
	kind: String,
	/// Beginning of an id: a source, or a source and category: `Materials/metal`
	within: String,
	/// At most so many (200)
	limit: Option<usize>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Save {
	/// What to keep: objects/Chair, collections/Kitchen, materials/Gold, node_groups/Scatter ...; empty = the active object
	item: String,
	/// Name of the asset; empty = that of the item
	name: String,
	/// Folders below the library: `Furniture/Chairs`
	category: String,
	tags: Vec<String>,
	description: String,
	/// A library from asset.folders; empty = the one of this program
	library: String,
	/// Replace an asset of this name
	replace: bool,
	/// Leave out the picture
	no_picture: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Named {
	/// Its id from asset.list
	asset: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Folders {
	/// A folder whose .r3d files become assets
	add: String,
	/// A folder that no longer is a library; its files stay
	remove: String,
}
/// Characters that a file name cannot have become spaces.
fn safe(s: &str) -> String {
	let t: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
	t.trim_matches(|c: char| c == ' ' || c == '.').to_string()
}
fn save(s: &mut Session, a: Save) -> Result<Json> {
	let r = if a.item.is_empty() { s.active()?.into() } else { item(&s.doc, &a.item)? };
	let (mut d, root) = library::extract(&s.doc, r)?;
	let name = safe(if a.name.is_empty() { s.doc.name_of(r).unwrap_or("Asset") } else { &a.name });
	if name.is_empty() {
		bail!("the asset needs a name");
	}
	// pictures travel with the asset, and what cannot is found from everywhere
	for i in d.images.ids() {
		let path = d.images.get(i).unwrap().path.clone();
		if let (Some(r), Some(dir)) = (path.strip_prefix("//"), &s.doc.dir) {
			d.images.get_mut(i).unwrap().path = dir.join(r).to_string_lossy().into_owned();
		}
		let x = d.images.get(i).unwrap();
		if !x.packed && matches!(x.source, ImageSource::File | ImageSource::Tiled) && !matches!(x.pixels, Pixels::None) {
			d.images.get_mut(i).unwrap().packed = true;
		}
	}
	let l = folders();
	let home = if a.library.is_empty() { l.first() } else { l.iter().find(|f| f.0 == a.library) }.with_context(|| format!("no library '{}'; asset.folders lists them", a.library))?;
	let parts: Vec<String> = a.category.split(['/', '\\']).map(safe).filter(|p| !p.is_empty()).collect();
	let to = parts.iter().fold(home.1.clone(), |d, p| d.join(p)).join(format!("{name}.r3d"));
	if to.exists() && !a.replace {
		bail!("'{name}' is there already; give another name or replace: true");
	}
	file::save(&d, &to)?;
	let card = Card { item: d.path_of(root), description: a.description, tags: a.tags };
	std::fs::write(to.with_extension("json"), serde_json::to_vec_pretty(&card)?)?;
	let mut problem = Json::Null;
	let paint = *PAINTER.read();
	if let Some(p) = paint.filter(|_| !a.no_picture)
		&& let Err(e) = p(s, &d, root, &to.with_extension("png"))
	{
		problem = json!(format!("no picture: {e:#}"));
	}
	let id = read(&to, &home.0, &parts.join("/")).map(|x| x.id);
	Ok(json!({ "asset": id, "file": to.display().to_string(), "problem": problem }))
}

pub fn register(r: &mut Registry) {
	r.add::<List, _, _>("asset.list", "List Assets", "Ready things to put into the scene: materials and node groups that come with the program, and what was kept with asset.save.", |_, a| {
		let mut l = all();
		l.retain(|x| x.fits(&a.search) && (a.kind.is_empty() || x.kind == a.kind) && x.id.starts_with(&a.within));
		let n = l.len();
		let l: Vec<Json> = l.iter().take(a.limit.unwrap_or(200)).map(|x| json!({ "id": x.id, "kind": x.kind, "description": x.description, "tags": x.tags })).collect();
		Ok(json!({ "count": n, "assets": l }))
	})
	.no_undo();
	r.add::<Place, _, _>("asset.add", "Add Asset", "Put an asset into the scene: objects at a place, materials and node groups on objects, a world as the world of the scene.", |s, a| add(s, &a)).menu("Add");
	r.add::<Save, _, _>("asset.save", "Save as Asset", "Keep an object with everything below it, a collection, a material, a node group or a world in the asset library, for every project.", save).no_undo().menu("File");
	r.add::<Named, _, _>("asset.delete", "Delete Asset", "Delete an asset of the user from its library, with its files. Projects that use it keep their copies.", |_, a| {
		let x = find(&a.asset)?;
		let f = x.file.context("this one comes with the program")?;
		std::fs::remove_file(&f).with_context(|| f.display().to_string())?;
		["json", "png"].iter().for_each(|e| drop(std::fs::remove_file(f.with_extension(e))));
		Ok(json!({ "deleted": x.id }))
	})
	.no_undo();
	r.add::<Folders, _, _>("asset.folders", "Asset Folders", "The folders of the asset library. Add one of a team or a project: every .r3d file in it is an asset.", |s, a| {
		let mut l: Vec<PathBuf> = folders().into_iter().skip(1).map(|f| f.1).collect();
		if !a.add.is_empty() {
			let p = s.abs_path(&a.add);
			if !p.is_dir() {
				bail!("{} is no folder", p.display());
			}
			if !l.contains(&p) {
				l.push(p);
			}
		}
		if !a.remove.is_empty() {
			let (p, n) = (s.abs_path(&a.remove), l.len());
			l.retain(|x| *x != p && !folders().iter().any(|f| f.0 == a.remove && f.1 == *x));
			if l.len() == n {
				bail!("'{}' is not among the added folders", a.remove);
			}
		}
		if !(a.add.is_empty() && a.remove.is_empty()) {
			let d = crate::data_dir().context("no place for settings")?;
			std::fs::create_dir_all(&d)?;
			std::fs::write(d.join("libraries.json"), serde_json::to_vec_pretty(&l)?)?;
		}
		Ok(json!({ "folders": folders().iter().map(|f| json!({ "name": f.0, "path": f.1.display().to_string() })).collect::<Vec<_>>() }))
	})
	.no_undo();
}
