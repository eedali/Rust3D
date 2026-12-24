//! Parts of other projects: copied in, or linked, so that they follow their file.
//!
//! A linked part is an ordinary part of the project with a note of where it comes from. When the project is opened and
//! that file has changed since, the part is read again in its place: whatever uses it keeps using it. When the file is
//! gone, the last state is still there. What was changed here stays changed (see [`crate::merge`]) until `library.reset`.
use crate::commands::{add_object, refs_of, set_world, wild};
use crate::merge::{self, Keep, Pool};
use crate::reflect::{Reflect, split};
use crate::rename::join;
use crate::{Collection, DataKind, DataRef, Document, Id, InstanceKind, Object, Registry, Session, TreeKind, Value, file};
use anyhow::{Context, Result, bail};
use glam::Vec3;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Where something in this project came from.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
	/// as it was given; `//` stands for the folder of this project
	pub file: String,
	/// path of the part in that file: `collections/Chair`
	pub item: String,
	/// follow the file; else this only remembers what is here already
	pub live: bool,
	/// time of the file when it was read, in milliseconds
	pub modified: u64,
	/// what came along: here, and its path there
	pub blocks: Vec<(DataRef, String)>,
	/// how each of them was read, by its path there: what differs from this was changed here
	#[serde(skip_serializing_if = "BTreeMap::is_empty")]
	pub base: BTreeMap<String, Json>,
}
pub type Map = FxHashMap<DataRef, DataRef>;

/// What to do with a datablock of the other project.
enum Way {
	Copy,
	/// it is here already: use that, and do not look at what it needs
	Known(DataRef),
	/// write it over this one
	Over(DataRef),
	/// it was deleted here
	Gone,
}

/// Copy some datablocks of another document and everything they need. References and drivers find the copies.
/// `same`: the other document is a part of this one, its collections are here.
pub fn bring(d: &mut Document, o: &Document, roots: &[DataRef], same: bool) -> Map {
	let here: Vec<DataRef> = if same { o.refs(DataKind::Collection).into_iter().filter(|r| o.name_of(*r) == d.name_of(*r)).collect() } else { Vec::new() };
	walk(d, o, roots, &mut |r| if here.contains(&r) { Way::Known(r) } else { Way::Copy })
}
fn walk(d: &mut Document, o: &Document, roots: &[DataRef], way: &mut dyn FnMut(DataRef) -> Way) -> Map {
	let mut map = Map::default();
	let mut new = Vec::new();
	let mut stack: Vec<DataRef> = roots.iter().rev().copied().collect();
	while let Some(r) = stack.pop() {
		if map.contains_key(&r) || r.kind == DataKind::Scene {
			continue;
		}
		let n = match way(r) {
			Way::Known(n) => {
				map.insert(r, n);
				continue;
			}
			Way::Gone => continue,
			Way::Over(n) => d.write_from(n, o, r).then_some(n),
			Way::Copy => d.copy_from(o, r),
		};
		let Some(n) = n else { continue };
		map.insert(r, n);
		new.push(n);
		stack.extend(refs_of(o, r));
	}
	let names: FxHashMap<(DataKind, String), String> = map.iter().filter_map(|(r, n)| Some(((r.kind, o.name_of(*r)?.to_string()), d.name_of(*n)?.to_string()))).collect();
	for n in new {
		if let Some(b) = d.block_mut(n) {
			remap(b, &map);
		}
		let Some(a) = d.anim_mut(n) else { continue };
		remap(a, &map);
		for v in a.drivers.iter_mut().flat_map(|d| &mut d.vars) {
			let place = !matches!(v.kind.as_str(), "" | "property");
			for p in [&mut v.path, &mut v.other] {
				let mut s = split(p);
				let (i, k) = match s.first().and_then(|f| DataKind::from_root(f)) {
					Some(k) if s.len() > 1 => (1, k),
					_ if place && !s.is_empty() => (0, DataKind::Object),
					_ => continue,
				};
				if let Some(n) = names.get(&(k, s[i].clone())).filter(|n| **n != s[i]) {
					s[i].clone_from(n);
					*p = join(&s);
				}
			}
		}
	}
	map
}
/// References lead to the copies; those to things that did not come along lead nowhere.
fn remap(b: &mut dyn Reflect, map: &Map) {
	for f in b.fields() {
		let Some(c) = b.child_mut(&f.name) else { continue };
		match c.value() {
			Value::Ref(r) => {
				let _ = c.assign(&map.get(&r).map_or(Value::None, |n| Value::Ref(*n)));
			}
			Value::List(_) | Value::Map(_) => remap(c, map),
			_ => {}
		}
	}
}

/// An object with everything below it, free of its parent; other things as they are.
fn part(o: &Document, item: DataRef) -> (Document, Vec<DataRef>) {
	let mut o = o.clone();
	let Some(root) = item.id::<Object>() else { return (o, vec![item]) };
	if o.objects.get(root).is_some_and(|x| x.parent != Id::NONE) {
		let w = o.world_matrix(root);
		let x = o.objects.get_mut(root).unwrap();
		x.parent = Id::NONE;
		set_world(&mut o, root, w);
	}
	let mut l = vec![root];
	let mut i = 0;
	while i < l.len() {
		let up = l[i];
		l.extend(o.objects.iter().filter(|(_, x)| x.parent == up).map(|x| x.0));
		i += 1;
	}
	(o, l.into_iter().map(Into::into).collect())
}
/// A project that holds one thing and what it needs. An object stands at the origin.
pub fn extract(o: &Document, item: DataRef) -> Result<(Document, DataRef)> {
	let (mut o, roots) = part(o, item);
	if let Some(r) = item.id::<Object>() {
		o.objects.get_mut(r).unwrap().location = Vec3::ZERO;
	}
	let mut d = Document::new();
	if item.kind == DataKind::World {
		let w = d.active_scene().world;
		d.worlds.remove(w);
	}
	let map = bring(&mut d, &o, &roots, false);
	let root = *map.get(&item).context("this cannot be taken out of the project")?;
	let home = d.active_scene().collection;
	match root.kind {
		DataKind::Object => {
			let l: Vec<Id<Object>> = roots.iter().filter_map(|r| map.get(r)?.id()).collect();
			d.collections.get_mut(home).unwrap().objects.extend(l);
		}
		DataKind::Collection => d.collections.get_mut(home).unwrap().children.push(root.id().unwrap()),
		DataKind::World => d.active_scene_mut().world = root.id().unwrap(),
		_ => {}
	}
	Ok((d, root))
}

fn age(p: &Path) -> Option<u64> {
	Some(std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64)
}
/// A datablock by its path: `objects/Chair`.
pub fn item(d: &Document, path: &str) -> Result<DataRef> {
	let s = split(path);
	let kind = s.first().and_then(|k| DataKind::from_root(k)).with_context(|| format!("'{path}': expected objects/Name, collections/Name, materials/Name ..."))?;
	d.lookup(kind, s.get(1).map_or("", |x| x)).with_context(|| format!("no {path}"))
}

/// Bring one thing of a file into the project. What came from there before is used again, except objects and collections.
pub fn take(d: &mut Document, name: &str, what: &str, live: bool) -> Result<(DataRef, Vec<Id<Object>>)> {
	let at = file::place(d, name);
	let o = file::load(&at)?;
	let it = item(&o, what)?;
	let modified = age(&at).unwrap_or(0);
	// a second link to the same thing is the same thing
	if live && let Some(l) = d.links.iter().find(|l| l.live && l.file == name && l.item == what) {
		let r = l.blocks.iter().find(|b| b.1 == what && d.name_of(b.0).is_some()).map(|b| b.0);
		if let Some(r) = r.filter(|r| r.kind != DataKind::Object) {
			return Ok((r, Vec::new()));
		}
	}
	let here: FxHashMap<String, DataRef> = d
		.links
		.iter()
		.filter(|l| !live && !l.live && l.file == name && l.modified == modified)
		.flat_map(|l| &l.blocks)
		.filter(|b| !matches!(b.0.kind, DataKind::Object | DataKind::Collection | DataKind::Action) && d.name_of(b.0).is_some())
		.map(|b| (b.1.clone(), b.0))
		.collect();
	let (o, roots) = part(&o, it);
	let map = walk(d, &o, &roots, &mut |r| here.get(&o.path_of(r)).map_or(Way::Copy, |n| Way::Known(*n)));
	let root = *map.get(&it).with_context(|| format!("{what} cannot be brought in"))?;
	let mut blocks: Vec<_> = map.iter().map(|(r, n)| (*n, o.path_of(*r))).collect();
	blocks.sort();
	let base = if live { blocks.iter().map(|b| (b.1.clone(), merge::remember(d, b.0))).collect() } else { BTreeMap::new() };
	Arc::make_mut(&mut d.links).push(Link { file: name.into(), item: what.into(), live, modified, blocks, base });
	Ok((root, roots.iter().filter_map(|r| map.get(r)?.id()).collect()))
}

/// Read again what is linked and has changed, or all of it. Returns what went wrong.
pub fn refresh(d: &mut Document, all: bool) -> Vec<String> {
	// what was deleted here is no longer linked
	if d.links.iter().any(|l| l.live && root(d, l).is_none()) {
		let l = d.links.iter().filter(|l| !l.live || root(d, l).is_some()).cloned().collect();
		d.links = Arc::new(l);
	}
	let mut bad = Vec::new();
	for i in 0..d.links.len() {
		let l = d.links[i].clone();
		let at = file::place(d, &l.file);
		if !l.live || !all && age(&at) == Some(l.modified) {
			continue;
		}
		match reload(d, &l, &at, &|_| true) {
			Ok(n) => Arc::make_mut(&mut d.links)[i] = n,
			Err(e) => bad.push(format!("{} of {}: {e:#}", l.item, l.file)),
		}
	}
	bad
}
/// The linked part itself.
fn root(d: &Document, l: &Link) -> Option<DataRef> {
	l.blocks.iter().find(|b| b.1 == l.item && d.name_of(b.0).is_some()).map(|b| b.0)
}
/// What was changed here since a part was read, by path. Where a linked object stands, and whether it is seen, is not a change.
pub fn changes(d: &Document, l: &Link) -> Vec<String> {
	let mut out = Vec::new();
	let mut pool = Pool::default();
	for (r, there) in &l.blocks {
		let Some(b) = l.base.get(there) else { continue };
		let own = r.kind == DataKind::Object && *there == l.item;
		match merge::tree(d, *r, &mut pool) {
			Some(m) => {
				let path = d.path_of(*r);
				let mut c = Vec::new();
				merge::changes(&path, b, &m, &mut c);
				let place = |p: &str| p[path.len()..].split('/').nth(1).is_some_and(|k| OWN.contains(&k));
				out.extend(c.into_iter().filter(|p| !own || !place(p)));
			}
			None if solid(*r) => out.push(there.clone()),
			None => {}
		}
		pool.clear();
	}
	out
}
const OWN: [&str; 9] = ["location", "rotation_mode", "rotation_euler", "rotation_quaternion", "scale", "parent", "parent_inverse", "hide_viewport", "hide_render"];
/// Things that are missed when they are deleted; other datablocks come and go with those that use them.
fn solid(r: DataRef) -> bool {
	matches!(r.kind, DataKind::Object | DataKind::Collection)
}
/// Read a link again. `keep`: which of the changes made here stay.
fn reload(d: &mut Document, l: &Link, at: &Path, keep: Keep) -> Result<Link> {
	let was = d.clone();
	let o = file::load(at)?;
	let it = item(&o, &l.item)?;
	let (o, roots) = part(&o, it);
	let here: FxHashMap<&str, DataRef> = l.blocks.iter().filter(|b| d.name_of(b.0).is_some()).map(|b| (b.1.as_str(), b.0)).collect();
	// a linked object stays where it was put
	let own: Option<(Id<Object>, Object)> = here.get(l.item.as_str()).and_then(|r| r.id()).and_then(|i| Some((i, d.objects.get(i)?.clone())));
	let gone: Vec<(DataRef, String)> = l.blocks.iter().filter(|b| solid(b.0) && !here.contains_key(b.1.as_str()) && merge::stays(keep, &b.1)).cloned().collect();
	let map = walk(d, &o, &roots, &mut |r| {
		let p = o.path_of(r);
		match here.get(p.as_str()) {
			Some(n) => Way::Over(*n),
			None if gone.iter().any(|g| g.1 == p) => Way::Gone,
			None => Way::Copy,
		}
	});
	let mut blocks: Vec<_> = map.iter().map(|(r, n)| (*n, o.path_of(*r))).collect();
	blocks.sort();
	// remember the new version, then make the changes again
	let mut base = BTreeMap::new();
	let mut pool = Pool::default();
	for (n, p) in &blocks {
		let there = merge::tree(d, *n, &mut pool).unwrap_or_default();
		if let Some(b) = l.base.get(p) {
			merge::restore(d, &was, *n, b, &there, keep, &mut pool).with_context(|| format!("the changes of {}", was.path_of(*n)))?;
		}
		base.insert(p.clone(), merge::thin(there));
		pool.clear();
	}
	for g in gone {
		if let Some(b) = l.base.get(&g.1).filter(|_| o.lookup(g.0.kind, &split(&g.1)[1]).is_some()) {
			base.insert(g.1.clone(), b.clone());
			blocks.push(g);
		}
	}
	if let Some((i, was)) = own {
		let x = d.objects.get_mut(i).unwrap();
		(x.location, x.rotation_mode, x.rotation_euler, x.rotation_quaternion, x.scale) = (was.location, was.rotation_mode, was.rotation_euler, was.rotation_quaternion, was.scale);
		(x.parent, x.parent_inverse, x.selected, x.hide_viewport, x.hide_render) = (was.parent, was.parent_inverse, was.selected, was.hide_viewport, was.hide_render);
	}
	// new objects below a linked one lie in the collection of the linked one
	let fresh: Vec<Id<Object>> = roots.iter().filter_map(|r| map.get(r)).filter(|n| !here.values().any(|h| h == *n)).filter_map(|n| n.id()).collect();
	if let Some(o) = it.id::<Object>().and_then(|i| map.get(&i.into())).and_then(|r| r.id::<Object>()) {
		let c = d.collections.iter().find(|c| c.1.objects.contains(&o)).map(|c| c.0);
		if let Some(c) = c.filter(|_| !fresh.is_empty()).and_then(|c| d.collections.get_mut(c)) {
			c.objects.extend(fresh);
		}
	}
	Ok(Link { modified: age(at).unwrap_or(0), blocks, base, ..l.clone() })
}

/// Give what was brought in its place: objects in the scene, materials on objects, a world to the scene.
pub fn put(s: &mut Session, root: DataRef, objects: Vec<Id<Object>>, at: Option<[f32; 3]>, on: &[String], instance: bool) -> Result<Json> {
	let path = s.doc.path_of(root);
	let name = s.doc.name_of(root).unwrap_or_default().to_string();
	match root.kind {
		DataKind::Object => {
			let i: Id<Object> = root.id().unwrap();
			let home = s.doc.active_scene().collection;
			s.doc.collections.get_mut(home).context("no collection")?.objects.extend(objects);
			if let Some(p) = at {
				s.doc.objects.get_mut(i).unwrap().location = p.into();
			}
			s.doc.select_only(&[i]);
			Ok(json!({ "item": path, "object": name }))
		}
		DataKind::Collection if instance => {
			let o = Object { instance_kind: InstanceKind::Collection, instance_collection: root.id().unwrap(), location: at.unwrap_or_default().into(), ..Object::new(&name, None) };
			let r = add_object(s, o)?;
			Ok(json!({ "item": path, "object": r["object"].as_str().or(r["name"].as_str()) }))
		}
		DataKind::Collection => {
			let c: Id<Collection> = root.id().unwrap();
			let home = s.doc.active_scene().collection;
			s.doc.collections.get_mut(home).context("no collection")?.children.push(c);
			let l: Vec<Id<Object>> = s.doc.collection_tree(c).into_iter().flat_map(|c| s.doc.collections.get(c).unwrap().objects.clone()).collect();
			if let Some(p) = at {
				for o in &l {
					let x = s.doc.objects.get(*o).unwrap();
					if x.parent == Id::NONE || !l.contains(&x.parent) {
						s.doc.objects.get_mut(*o).unwrap().location += Vec3::from(p);
					}
				}
			}
			s.doc.select_only(&l);
			Ok(json!({ "item": path, "objects": l.iter().filter_map(|o| Some(s.doc.objects.get(*o)?.name.clone())).collect::<Vec<_>>() }))
		}
		DataKind::Material => {
			if s.reg.get("material.assign").is_none() || on.is_empty() && s.doc.selected().is_empty() {
				return Ok(json!({ "item": path }));
			}
			let r = s.run("material.assign", json!({ "material": name, "objects": on }))?;
			Ok(json!({ "item": path, "assigned": r }))
		}
		DataKind::NodeGroup if s.reg.get("nodes.add").is_some() && s.doc.node_groups.get(root.id().unwrap()).is_some_and(|g| g.nodes.kind == TreeKind::Geometry) => {
			let l = s.targets(on).unwrap_or_default();
			let names: Vec<String> = l.iter().filter_map(|o| s.doc.objects.get(*o)).filter(|o| o.data.is_some_and(|d| matches!(d.kind, DataKind::Mesh | DataKind::Curve))).map(|o| o.name.clone()).collect();
			if names.is_empty() {
				return Ok(json!({ "item": path }));
			}
			let r = s.run("nodes.add", json!({ "group": name, "objects": names }))?;
			Ok(json!({ "item": path, "modifiers": r }))
		}
		DataKind::World => {
			s.doc.active_scene_mut().world = root.id().unwrap();
			Ok(json!({ "item": path }))
		}
		_ => Ok(json!({ "item": path })),
	}
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Take {
	/// The .r3d file; `//` stands for the folder of this project
	path: String,
	/// What to take: objects/Chair, collections/Kitchen, materials/Gold, node_groups/Scatter, worlds/Studio ... `*` works in names
	items: Vec<String>,
	/// Where objects are put; without it they stay where they are in their file
	location: Option<[f32; 3]>,
	/// Objects that get a material; empty = the selected ones
	objects: Vec<String>,
	/// A collection as one instance instead of its objects; a linked collection always comes this way
	instance: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Look {
	/// The .r3d file
	path: String,
	/// Only one kind: objects, collections, materials, node_groups, worlds, actions, images ...
	kind: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Which {
	/// Links by item or file, `*` works; empty = all
	links: Vec<String>,
}
impl Which {
	fn fits(&self, l: &Link) -> bool {
		self.links.is_empty() || self.links.iter().any(|w| wild(w, &l.item) || wild(w, &l.file))
	}
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Reset {
	/// Links by item or file, `*` works; empty = all
	links: Vec<String>,
	/// Changes as library.list names them, `*` works, a part of a path stands for all below it; empty = all
	changes: Vec<String>,
}

fn bring_in(s: &mut Session, a: Take, live: bool) -> Result<Json> {
	if a.items.is_empty() {
		bail!("name the items; library.contents lists what a file has");
	}
	let o = file::read(&file::place(&s.doc, &a.path))?;
	let mut out = Vec::new();
	for w in &a.items {
		let l: Vec<String> = match w.split_once('/').filter(|w| w.1.contains('*')) {
			Some((k, n)) => {
				let kind = DataKind::from_root(k).with_context(|| format!("no kind '{k}'"))?;
				o.refs(kind).into_iter().filter(|r| wild(n, o.name_of(*r).unwrap_or_default())).map(|r| o.path_of(r)).collect()
			}
			None => vec![w.clone()],
		};
		if l.is_empty() {
			bail!("nothing in {} fits '{w}'", a.path);
		}
		for w in l {
			let (r, objects) = take(&mut s.doc, &a.path, &w, live)?;
			out.push(put(s, r, objects, a.location, &a.objects, a.instance || live)?);
		}
	}
	Ok(json!({ "brought": out }))
}

pub fn register(r: &mut Registry) {
	r.add::<Look, _, _>("library.contents", "Contents of a File", "List what another project holds, without opening it: names for library.append and library.link.", |s, a| {
		let o = file::read(&file::place(&s.doc, &a.path))?;
		let used = |r: DataRef| match r.kind {
			DataKind::Object => o.objects.get(r.id().unwrap()).and_then(|x| Some(json!({ "name": x.name, "data": o.path_of(x.data?) }))),
			DataKind::Collection => o.collections.get(r.id().unwrap()).map(|x| json!({ "name": x.name, "objects": x.objects.len(), "collections": x.children.len() })),
			_ => None,
		};
		let l: serde_json::Map<String, Json> = DataKind::ALL
			.iter()
			.filter(|k| a.kind.is_empty() || k.1 == a.kind)
			.map(|k| (k.1.to_string(), o.refs(k.0).into_iter().map(|r| used(r).unwrap_or_else(|| json!(o.name_of(r)))).collect::<Vec<_>>()))
			.filter(|x| !x.1.is_empty())
			.map(|(k, l)| (k, json!(l)))
			.collect();
		Ok(Json::Object(l))
	})
	.no_undo();
	r.add::<Take, _, _>("library.append", "Append Items", "Copy things of another project into this one with all they need. Meshes, materials and pictures that came from the same file before are used again.", |s, a| bring_in(s, a, false)).menu("File");
	r.add::<Take, _, _>("library.link", "Link Items", "Bring things of another project in and let them follow their file: when it changes, they change the next time this project is opened, or with library.refresh. A collection comes as one instance; a linked object keeps the place it gets here.", |s, a| bring_in(s, a, true)).menu("File");
	r.add::<Which, _, _>("library.list", "List Links", "What is linked from other files, whether these files are there and have changed since, and what was changed here.", |s, a| {
		let l: Vec<Json> = s
			.doc
			.links
			.iter()
			.filter(|l| l.live && a.fits(l))
			.map(|l| {
				let now = age(&file::place(&s.doc, &l.file));
				json!({ "item": l.item, "file": l.file, "here": root(&s.doc, l).map(|r| s.doc.path_of(r)), "parts": l.blocks.len(), "missing": now.is_none(), "changed": now.is_some_and(|t| t != l.modified), "changes": changes(&s.doc, l) })
			})
			.collect();
		Ok(json!({ "links": l }))
	})
	.no_undo();
	r.add::<crate::NoParams, _, _>("library.refresh", "Refresh Links", "Read everything that is linked from its files again. What was changed here stays; library.reset gives it up.", |s, _| {
		let bad = refresh(&mut s.doc, true);
		Ok(json!({ "links": s.doc.links.iter().filter(|l| l.live).count(), "problems": bad }))
	})
	.menu("File");
	r.add::<Reset, _, _>("library.reset", "Drop Changes of Links", "Give up what was changed here in linked parts, all of it or some, and show them as their file has them.", |s, a| {
		let which = Which { links: a.links };
		let mut n = Vec::new();
		for i in 0..s.doc.links.len() {
			let l = s.doc.links[i].clone();
			if !l.live || !which.fits(&l) || root(&s.doc, &l).is_none() {
				continue;
			}
			let keep = |p: &str| !a.changes.is_empty() && !a.changes.iter().any(|w| wild(w, p));
			let c: Vec<String> = changes(&s.doc, &l).into_iter().filter(|p| !merge::stays(&keep, p)).collect();
			if c.is_empty() {
				continue;
			}
			let at = file::place(&s.doc, &l.file);
			let new = reload(&mut s.doc, &l, &at, &keep).with_context(|| format!("{} of {}", l.item, l.file))?;
			Arc::make_mut(&mut s.doc.links)[i] = new;
			n.extend(c);
		}
		if n.is_empty() {
			bail!("nothing like that was changed here; library.list names the changes");
		}
		Ok(json!({ "dropped": n }))
	})
	.menu("File");
	r.add::<Which, _, _>("library.make_local", "Make Local", "Cut links: the parts stay as they are now and no longer follow their file.", |s, a| {
		let mut n = 0;
		for l in Arc::make_mut(&mut s.doc.links).iter_mut().filter(|l| l.live && a.fits(l)) {
			l.live = false;
			l.base.clear();
			n += 1;
		}
		// links alone do not count as a change of the project
		let scene = s.doc.scene;
		s.doc.scenes.get_mut(scene);
		Ok(json!({ "cut": n }))
	})
	.menu("File");
}
