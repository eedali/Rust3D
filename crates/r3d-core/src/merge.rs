//! Changes made here to parts of other files: how they are found, and how they go on when the file has a new version.
//!
//! A linked part remembers how it was read. What differs from that is a change made here, and it wins: a new version of
//! the file changes everything else. Lists go by the names (or ids) of their entries, so that a modifier added there and
//! one changed here do not get in each other's way. Shapes cannot be mixed: when both sides changed the points of a mesh,
//! the mesh stays as it is here.
use crate::buf::{BlobStore, with_blobs};
use crate::reflect::seg;
use crate::{Buf, DataKind, DataRef, Document, Image, Pixels, Sound};
use anyhow::{Context, Result};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value as Json, json};
use std::sync::Arc;

/// Arrays by their digest.
pub type Pool = FxHashMap<String, Arc<Vec<u8>>>;
/// Longer lists are remembered by their digest only.
const LONG: usize = 20_000;
const LONG_KEYS: usize = 64;

fn mix(h: &mut [u64; 2], w: u64) {
	h[0] = (h[0] ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
	h[1] = (h[1].wrapping_add(w) ^ (h[1] >> 32)).wrapping_mul(0xc2b2_ae3d_27d4_eb4f).rotate_left(23);
}
fn digest(b: &[u8]) -> String {
	let mut h = [b.len() as u64, 0x1656_67b1_9e37_79f9];
	let (words, rest) = b.as_chunks::<8>();
	words.iter().for_each(|w| mix(&mut h, u64::from_le_bytes(*w)));
	rest.iter().for_each(|x| mix(&mut h, *x as u64 + 1));
	format!("array#{:016x}{:016x}", h[0], h[1])
}
fn is_array(j: &Json) -> bool {
	j.as_str().is_some_and(|s| s.starts_with("array#"))
}
fn leaves(j: &Json) -> usize {
	match j {
		Json::Array(l) => 1 + l.iter().map(leaves).sum::<usize>(),
		Json::Object(m) => 1 + m.values().map(leaves).sum::<usize>(),
		_ => 1,
	}
}
fn long(l: &[Json]) -> bool {
	l.len() > LONG_KEYS && (l[0].get("frame").is_some() || leaves(&l[0]) * l.len() > LONG && l.iter().map(leaves).sum::<usize>() > LONG)
}
fn digest_of(l: &[Json]) -> String {
	digest(&serde_json::to_vec(l).unwrap_or_default()).replacen("array#", "list#", 1)
}
/// What is remembered of a tree.
pub fn thin(j: Json) -> Json {
	match j {
		Json::Array(l) if long(&l) => Json::String(digest_of(&l)),
		Json::Array(l) => Json::Array(l.into_iter().map(thin).collect()),
		Json::Object(m) => Json::Object(m.into_iter().map(|(k, x)| (k, thin(x))).collect()),
		j => j,
	}
}
/// Whether a value is still what is remembered.
fn same(b: &Json, x: &Json) -> bool {
	match (b, x) {
		(Json::String(s), Json::Array(l)) => s.starts_with("list#") && *s == digest_of(l),
		(Json::Array(a), Json::Array(l)) => a.len() == l.len() && a.iter().zip(l).all(|(a, x)| same(a, x)),
		(Json::Object(a), Json::Object(m)) => a.len() == m.len() && a.iter().all(|(k, a)| m.get(k).is_some_and(|x| same(a, x))),
		_ => b == x,
	}
}

/// Pixels and samples that lie in a file of their own.
fn beside(i: &Image) -> bool {
	!i.path.is_empty() && !i.packed && !i.dirty
}
/// A datablock as a tree of values; its large arrays go into `pool` and leave their digest.
pub fn tree(d: &Document, r: DataRef, pool: &mut Pool) -> Option<Json> {
	use DataKind::*;
	if !matches!(r.kind, Mesh | Curve | Image | Lattice | Drawing | Volume | Hair | Font) {
		return d.block_tree(r);
	}
	let (j, s) = with_blobs(BlobStore::default(), || match r.id::<crate::Image>().and_then(|i| d.images.get(i)).filter(|i| beside(i)) {
		Some(i) => serde_json::to_value(crate::Image { pixels: Pixels::None, ..i.clone() }).ok(),
		None => d.block_tree(r),
	});
	let mut j = j?;
	let names: Vec<String> = s.blobs.iter().map(|b| digest(b)).collect();
	pool.extend(names.iter().cloned().zip(s.blobs));
	each_text(&mut j, &mut |t| {
		if let Some(n) = t.strip_prefix("blob:").and_then(|i| names.get(i.parse::<usize>().ok()?)) {
			t.clone_from(n);
		}
	});
	// keys are easier to compare one by one
	if let Some(a) = d.anim(r) {
		j["anim"] = serde_json::to_value(a).ok()?;
	}
	Some(j)
}
fn each_text(j: &mut Json, f: &mut dyn FnMut(&mut String)) {
	match j {
		Json::String(s) => f(s),
		Json::Array(l) => l.iter_mut().for_each(|x| each_text(x, f)),
		Json::Object(m) => m.values_mut().for_each(|x| each_text(x, f)),
		_ => {}
	}
}
/// Write a tree over a datablock. `was`: the document from before, for what lies in files of its own.
fn put(d: &mut Document, was: &Document, r: DataRef, mut j: Json, pool: &Pool) -> Result<()> {
	let mut blobs = Vec::new();
	each_text(&mut j, &mut |t| {
		if let Some(b) = pool.get(t) {
			blobs.push(b.clone());
			*t = format!("blob:{}", blobs.len() - 1);
		}
	});
	let (image, sound) = (r.id::<Image>().and_then(|i| d.images.get(i)).cloned(), r.id::<Sound>().and_then(|i| d.sounds.get(i)).cloned());
	with_blobs(BlobStore::reading(blobs), || d.set_block_tree(r, j)).0?;
	if let (Some(t), Some(i)) = (image, r.id::<Image>()) {
		let m = was.images.get(i).filter(|m| m.path != t.path).cloned();
		let n = d.images.get_mut(i).context("no image")?;
		if beside(n) && n.pixels == Pixels::None {
			let from = m.filter(|m| m.path == n.path).unwrap_or(t);
			(n.pixels, n.width, n.height) = (from.pixels, from.width, from.height);
		}
	}
	if let (Some(t), Some(i)) = (sound, r.id::<Sound>()) {
		let n = d.sounds.get_mut(i).context("no sound")?;
		let mine = was.sounds.get(i).filter(|m| m.path == n.path && m.path != t.path);
		n.samples = mine.map_or(if n.path == t.path { t.samples } else { Buf::default() }, |m| m.samples.clone());
	}
	Ok(())
}

/// Entries of lists are known by one of these.
const KEYS: [&str; 4] = ["id", "name", "path", "frame"];
fn known(e: &Json, key: &str) -> Option<String> {
	match e.get(key)? {
		Json::String(s) => Some(s.clone()),
		Json::Number(n) => Some(n.to_string()),
		_ => None,
	}
}
fn unique(l: &[Json], key: Option<&str>) -> Option<Vec<String>> {
	let mut seen = FxHashSet::default();
	l.iter().map(|e| key.map_or_else(|| (!e.is_f64()).then(|| e.to_string()), |k| known(e, k))).map(|k| k.filter(|k| seen.insert(k.clone()))).collect()
}
/// How the entries of these lists find each other: by a key, or as a whole when they are plain values or links of nodes.
fn matching(l: &[&[Json]]) -> Option<(Option<&'static str>, Vec<Vec<String>>)> {
	let by = |key: Option<&str>| l.iter().map(|l| unique(l, key)).collect::<Option<Vec<_>>>();
	let first = l.iter().find_map(|l| l.first())?;
	if first.is_object() && first.get("from_socket").is_none() {
		return KEYS.iter().find_map(|k| Some((Some(*k), by(Some(k))?)));
	}
	let even = l.iter().all(|x| x.len() == l[0].len()) && !first.is_object();
	(!even).then(|| by(None)).flatten().map(|k| (None, k))
}
/// The name an entry has in a path.
fn label(e: &Json, key: Option<&str>, i: usize) -> String {
	let n = e.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(seg);
	n.or_else(|| key.and_then(|k| known(e, k)).map(|k| seg(&k))).unwrap_or_else(|| i.to_string())
}
/// A variant of an enum with its content: `{"u8": ...}`. Two different ones cannot be mixed.
fn variants(a: &Map<String, Json>, b: &Map<String, Json>) -> bool {
	a.len() == 1 && b.len() == 1 && a.keys().next() != b.keys().next()
}
/// Selected, or a selection stored as an attribute: no change worth speaking of.
fn quiet(k: &str) -> bool {
	matches!(k, "selected" | "next" | "dirty") || k.starts_with('.')
}
fn is_tree(m: &Map<String, Json>) -> bool {
	["nodes", "links", "next"].iter().all(|k| m.contains_key(*k))
}
/// Nodes lie directly in their tree, as in property paths.
fn below(path: &str, m: &Map<String, Json>, k: &str) -> String {
	if k == "nodes" && is_tree(m) { path.into() } else { format!("{path}/{}", seg(k)) }
}
fn numbers(l: &[Json]) -> bool {
	l.iter().all(|x| x.is_number())
}

/// Paths of everything that is not as it was read.
pub fn changes(path: &str, b: &Json, m: &Json, out: &mut Vec<String>) {
	if same(b, m) {
		return;
	}
	match (b, m) {
		(Json::Object(a), Json::Object(c)) if !variants(a, c) => {
			for k in c.keys().chain(a.keys().filter(|k| !c.contains_key(*k))).filter(|k| !quiet(k)) {
				let p = below(path, c, k);
				match (a.get(k), c.get(k)) {
					(Some(a), Some(c)) => changes(&p, a, c, out),
					_ => out.push(p),
				}
			}
		}
		(Json::Array(a), Json::Array(c)) if !numbers(a) || !numbers(c) => match matching(&[a, c]) {
			Some((key, k)) => {
				let before = out.len();
				for (i, e) in c.iter().enumerate() {
					let p = format!("{path}/{}", label(e, key, i));
					match k[0].iter().position(|x| *x == k[1][i]) {
						Some(j) => changes(&p, &a[j], e, out),
						None => out.push(p),
					}
				}
				out.extend(a.iter().enumerate().filter(|(i, _)| !k[1].contains(&k[0][*i])).map(|(i, e)| format!("{path}/{}", label(e, key, i))));
				let of = |a: usize, b: usize| k[a].iter().filter(|x| k[b].contains(x)).cloned().collect::<Vec<_>>();
				if out.len() == before && of(0, 1) != of(1, 0) {
					out.push(path.into());
				}
			}
			None if a.len() == c.len() => a.iter().zip(c).enumerate().for_each(|(i, (a, c))| changes(&format!("{path}/{i}"), a, c, out)),
			None => out.push(path.into()),
		},
		_ => out.push(path.into()),
	}
}
/// Digests of the arrays of a tree by their place.
fn arrays(j: &Json, path: String, out: &mut FxHashMap<String, String>) {
	match j {
		Json::String(s) if is_array(j) => {
			out.insert(path, s.clone());
		}
		Json::Array(l) => l.iter().enumerate().for_each(|(i, x)| arrays(x, format!("{path}/{i}"), out)),
		Json::Object(m) => m.iter().filter(|(k, _)| !k.starts_with('.')).for_each(|(k, x)| arrays(x, format!("{path}/{k}"), out)),
		_ => {}
	}
}
fn arrays_of(j: &Json) -> FxHashMap<String, String> {
	let mut l = FxHashMap::default();
	arrays(j, String::new(), &mut l);
	l
}

/// Which changes made here stay, by their path.
pub type Keep<'a> = &'a dyn Fn(&str) -> bool;

/// `b` as it was read, `m` as it is here, `t` as the file has it now.
fn merge(keep: Keep, path: &str, b: &Json, m: &Json, t: &Json) -> Json {
	if !keep(path) || same(b, m) || m == t {
		return t.clone();
	}
	match (b, m, t) {
		(Json::Object(a), Json::Object(c), Json::Object(e)) if !variants(c, e) => {
			let moved;
			let c = if is_tree(c) {
				moved = renumber(a, c, e);
				&moved
			} else {
				c
			};
			let mut out = Map::new();
			for k in e.keys().chain(c.keys().filter(|k| !e.contains_key(*k))) {
				let p = below(path, c, k);
				let v = match (a.get(k), c.get(k), e.get(k)) {
					// a selection fits the shape it came with
					(_, _, t) if k.starts_with('.') => t.cloned(),
					(_, Some(m), Some(t)) if k == "next" => Some(if m.as_u64() > t.as_u64() { m.clone() } else { t.clone() }),
					(b, Some(m), Some(t)) => Some(merge(keep, &p, b.unwrap_or(&Json::Null), m, t)),
					(Some(_), None, Some(t)) => (!keep(&p)).then(|| t.clone()),
					(Some(b), Some(m), None) => (keep(&p) && !same(b, m)).then(|| m.clone()),
					(None, Some(m), None) => keep(&p).then(|| m.clone()),
					(_, _, t) => t.cloned(),
				};
				out.extend(v.map(|v| (k.clone(), v)));
			}
			Json::Object(out)
		}
		(Json::Array(a), Json::Array(c), Json::Array(e)) if !(numbers(a) && numbers(c) && numbers(e) && c.iter().any(|x| x.is_f64())) => match matching(&[a, c, e]) {
			Some((key, k)) => Json::Array(weave(keep, path, [a, c, e], key, &k)),
			None if a.len() == c.len() && a.len() == e.len() => Json::Array((0..a.len()).map(|i| merge(keep, &format!("{path}/{i}"), &a[i], &c[i], &e[i])).collect()),
			None => m.clone(),
		},
		_ => m.clone(),
	}
}
/// Lists whose entries know each other. The order is that of the file unless it was changed here.
fn weave(keep: Keep, path: &str, l: [&Vec<Json>; 3], key: Option<&str>, k: &[Vec<String>]) -> Vec<Json> {
	let at: Vec<FxHashMap<&str, usize>> = k.iter().map(|k| k.iter().enumerate().map(|(i, x)| (x.as_str(), i)).collect()).collect();
	let get = |n: usize, x: &str| at[n].get(x).map(|i| &l[n][*i]);
	let of = |a: usize, b: usize| k[a].iter().filter(|x| at[b].contains_key(x.as_str())).collect::<Vec<_>>();
	let value = |x: &str| -> Option<Json> {
		let (b, m, t) = (get(0, x), get(1, x), get(2, x));
		let i = at.iter().rev().find_map(|a| a.get(x)).copied().unwrap_or(0);
		let p = format!("{path}/{}", label(m.or(t).or(b)?, key, i));
		match (b, m, t) {
			(b, Some(m), Some(t)) => Some(merge(keep, &p, b.unwrap_or(&Json::Null), m, t)),
			(Some(_), None, t) => t.filter(|_| !keep(&p)).cloned(),
			(Some(b), Some(m), None) => (keep(&p) && !same(b, m)).then(|| m.clone()),
			(None, Some(m), None) => keep(&p).then(|| m.clone()),
			(None, None, t) => t.cloned(),
		}
	};
	let (first, second) = if of(0, 1) == of(1, 0) || !keep(path) { (2, 1) } else { (1, 2) };
	let mut out: Vec<(&str, Json)> = k[first].iter().filter_map(|x| Some((x.as_str(), value(x)?))).collect();
	let mut last = 0;
	for x in &k[second] {
		if let Some(i) = out.iter().position(|o| o.0 == x.as_str()) {
			last = i + 1;
		} else if !at[first].contains_key(x.as_str())
			&& let Some(v) = value(x)
		{
			out.insert(last, (x, v));
			last += 1;
		}
	}
	// one socket, one link: the one plugged in here
	let target = |e: &Json| Some((e.get("to")?.as_u64()?, e.get("to_socket")?.as_str()?.to_string()));
	if key.is_none() {
		let mine: Vec<_> = l[1].iter().zip(&k[1]).filter(|(_, x)| !at[0].contains_key(x.as_str())).filter_map(|(e, x)| Some((target(e)?, x.as_str()))).collect();
		let alone = |t: &(u64, String)| l[1].iter().filter(|e| target(e).as_ref() == Some(t)).count() == 1;
		out.retain(|(x, e)| target(e).is_none_or(|t| !mine.iter().any(|(o, y)| *o == t && y != x && alone(o))));
	}
	if key == Some("frame") {
		let f = |e: &Json| e.get("frame").and_then(|f| f.as_f64()).unwrap_or(0.0);
		out.sort_by(|a, b| f(&a.1).total_cmp(&f(&b.1)));
	}
	out.into_iter().map(|o| o.1).collect()
}
/// Nodes added here get other numbers and names than those added in the file.
fn renumber(b: &Map<String, Json>, m: &Map<String, Json>, t: &Map<String, Json>) -> Map<String, Json> {
	let nodes = |j: &Map<String, Json>| j.get("nodes").and_then(|n| n.as_array()).into_iter().flatten().filter_map(|n| Some((n.get("id")?.as_u64()?, n.get("name")?.as_str()?.to_string()))).collect::<Vec<_>>();
	let (old, there) = (nodes(b), nodes(t));
	let is_old = |id: u64| old.iter().any(|o| o.0 == id);
	let mut next = [m, t].iter().filter_map(|j| j.get("next")?.as_u64()).chain(there.iter().chain(&nodes(m)).map(|n| n.0 + 1)).max().unwrap_or(1);
	let mut names: FxHashSet<String> = there.iter().filter(|n| !is_old(n.0)).map(|n| n.1.clone()).collect();
	let mut map: FxHashMap<u64, u64> = FxHashMap::default();
	let mut m = m.clone();
	for n in m.get_mut("nodes").and_then(|n| n.as_array_mut()).into_iter().flatten() {
		let Some(id) = n.get("id").and_then(|i| i.as_u64()).filter(|i| !is_old(*i)) else { continue };
		if there.iter().any(|t| t.0 == id) {
			map.insert(id, next);
			n["id"] = json!(next);
			next += 1;
		}
		let name = n.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string();
		if names.contains(&name) {
			let stem = name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('.');
			let free = (1..).map(|i| format!("{stem}.{i:03}")).find(|n| !names.contains(n) && !there.iter().any(|t| t.1 == *n)).unwrap();
			n["name"] = json!(free);
			names.insert(free);
		}
	}
	let turn = |e: &mut Json, k: &str| {
		if let Some(n) = e.get(k).and_then(|x| x.as_u64()).and_then(|x| map.get(&x)) {
			e[k] = json!(n);
		}
	};
	m.get_mut("nodes").and_then(|n| n.as_array_mut()).into_iter().flatten().for_each(|n| turn(n, "frame"));
	m.get_mut("links").and_then(|n| n.as_array_mut()).into_iter().flatten().for_each(|l| ["from", "to"].iter().for_each(|k| turn(l, k)));
	m.insert("next".into(), json!(next));
	m
}

/// A datablock that was just read again gets back what was changed here. `was`: the document from before.
pub fn restore(d: &mut Document, was: &Document, r: DataRef, base: &Json, there: &Json, keep: Keep, pool: &mut Pool) -> Result<()> {
	let Some(m) = tree(was, r, pool) else { return Ok(()) };
	let path = was.path_of(r);
	if same(base, &m) || !keep(&path) {
		return Ok(());
	}
	let (ab, am, at) = (arrays_of(base), arrays_of(&m), arrays_of(there));
	let mut l = Vec::new();
	changes(&path, base, &m, &mut l);
	let all = l.iter().all(|p| stays(keep, p));
	// nothing new in the file, or a shape that both sides changed
	if all && (same(base, there) || ab != am && ab != at && am != at) {
		d.write_from(r, was, r);
		return Ok(());
	}
	put(d, was, r, merge(keep, &path, base, &m, there), pool)
}
/// Whether a change stays: neither it nor anything it lies in is given up.
pub fn stays(keep: Keep, path: &str) -> bool {
	keep(path) && path.match_indices('/').all(|(i, _)| keep(&path[..i]))
}
/// How a datablock is remembered.
pub fn remember(d: &Document, r: DataRef) -> Json {
	tree(d, r, &mut Pool::default()).map_or(Json::Null, thin)
}
