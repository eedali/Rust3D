//! The scene as one flat layer: Y up, metres, `UsdPreviewSurface` materials, `UsdSkel` skeletons and shapes.
use super::{Edit, Layer, Prim, V, bin, pack, text};
use crate::common::{Look, Space, look_of, pixels, png};
use crate::glb::Glb;
use crate::gltf_out::{Body, Package, Report, Settings, pack as gather};
use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3, Vec4};
use r3d_core::{Armature, AreaShape, Camera, CameraKind, DataRef, Document, Domain, Id, Light, LightKind, Material, WorldKind, attr};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value as Json;
use std::path::Path;
use std::sync::Arc;

type Trs = (Vec3, Quat, Vec3);
fn word(s: impl Into<String>) -> V {
	V::Word(s.into())
}
fn words(l: impl IntoIterator<Item = impl Into<String>>) -> V {
	V::Words(Arc::new(l.into_iter().map(Into::into).collect()))
}
fn floats(l: Vec<f32>, n: u8) -> V {
	V::Floats(Arc::new(l), n)
}
fn ints(l: Vec<i32>) -> V {
	V::Ints(Arc::new(l))
}
fn three(v: Vec3) -> V {
	V::Tuple(v.to_array().map(|v| v as f64).to_vec())
}
fn matrix(m: Mat4) -> V {
	V::Tuple(m.as_dmat4().to_cols_array().to_vec())
}
fn apis(p: &mut Prim, l: &[&str]) {
	if !l.is_empty() {
		p.meta.push(("apiSchemas".into(), V::Edit(Edit { explicit: false, items: l.iter().map(|s| word(*s)).collect(), deleted: vec![] })));
	}
}
/// Names of prims are letters, digits and `_`.
fn plain(s: &str) -> String {
	let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
	if t.is_empty() || t.starts_with(|c: char| c.is_ascii_digit()) { format!("_{t}") } else { t }
}
#[derive(Default)]
struct Taken(FxHashSet<String>);
impl Taken {
	fn name(&mut self, s: &str) -> String {
		let base = plain(s);
		let mut n = base.clone();
		let mut k = 1;
		while !self.0.insert(n.clone()) {
			n = format!("{base}_{k:03}");
			k += 1;
		}
		n
	}
}
fn named(kind: &str, title: &str, taken: &mut Taken) -> Prim {
	let mut p = Prim::new(kind, &taken.name(title));
	if p.name != title {
		p.meta.push(("displayName".into(), word(title)));
	}
	p
}

struct Row {
	node: usize,
	what: String,
	t: Vec<f32>,
	v: Vec<f32>,
}
struct Out<'a> {
	doc: &'a Document,
	set: &'a Settings,
	nodes: Vec<Json>,
	parent: Vec<Option<usize>>,
	kids: Vec<Vec<usize>>,
	bone: Vec<bool>,
	objects: Vec<Option<Id<r3d_core::Object>>>,
	bodies: Vec<Body>,
	names: Vec<String>,
	skins: Vec<Json>,
	/// inverse bind matrices of every skin
	binds: Vec<Vec<Mat4>>,
	/// skinned meshes by the node of their armature
	worn: FxHashMap<usize, Vec<usize>>,
	rows: Vec<Row>,
	fps: f64,
	start: f64,
	space: Space,
	mats: FxHashMap<Id<Material>, String>,
	looks: Prim,
	taken: Taken,
	files: Vec<(String, Vec<u8>)>,
	pictures: FxHashMap<String, String>,
	folder: String,
	shapes: FxHashMap<usize, Prim>,
	report: Report,
}

pub fn write(doc: &Document, path: &Path, set: &Settings) -> Result<Report> {
	let Package { json, bin, report, bodies, objects, space } = gather(doc, set)?;
	let g = Glb { json, bin, dir: Default::default() };
	let nodes = g.json["nodes"].as_array().context("the scene is empty")?.clone();
	let n = nodes.len();
	let (mut parent, mut kids) = (vec![None; n], vec![Vec::new(); n]);
	for (i, k) in nodes.iter().enumerate() {
		for c in k["children"].as_array().into_iter().flatten().filter_map(|c| c.as_u64()) {
			parent[c as usize] = Some(i);
			kids[i].push(c as usize);
		}
	}
	let skins = g.json["skins"].as_array().cloned().unwrap_or_default();
	let mut bone = vec![false; n];
	skins.iter().flat_map(|s| s["joints"].as_array().into_iter().flatten()).filter_map(|j| j.as_u64()).for_each(|j| bone[j as usize] = true);
	(0..n).for_each(|i| bone[i] |= objects[i].is_none() && nodes[i].get("mesh").is_none());
	let binds = skins.iter().map(|s| Ok(g.floats(s["inverseBindMatrices"].as_u64().context("a skin without its bind")? as usize)?.0.as_chunks::<16>().0.iter().map(Mat4::from_cols_array).collect())).collect::<Result<Vec<Vec<Mat4>>>>()?;
	let mut worn: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
	for i in 0..n {
		if let Some(s) = nodes[i]["skin"].as_u64() {
			worn.entry(skins[s as usize]["skeleton"].as_u64().unwrap_or(0) as usize).or_default().push(i);
		}
	}
	// ---- movement: a file has one time line
	let mut rows = Vec::new();
	let clips = g.json["animations"].as_array().cloned().unwrap_or_default();
	if let Some(a) = clips.first() {
		for c in a["channels"].as_array().into_iter().flatten() {
			let (Some(node), Some(s)) = (c["target"]["node"].as_u64(), c["sampler"].as_u64()) else { continue };
			let s = &a["samplers"][s as usize];
			let get = |k: &str| s[k].as_u64().and_then(|i| g.floats(i as usize).ok()).map(|f| f.0).unwrap_or_default();
			rows.push(Row { node: node as usize, what: c["target"]["path"].as_str().unwrap_or("").into(), t: get("input"), v: get("output") });
		}
	}
	let names = g.json["meshes"].as_array().into_iter().flatten().map(|m| m["name"].as_str().unwrap_or("Mesh").to_string()).collect();
	let sc = doc.active_scene();
	let kind = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
	let stem = crate::common::stem(path);
	let folder = if kind == "usdz" { "textures".to_string() } else { format!("{}_textures", plain(&stem)) };
	let mut o = Out {
		doc, set, nodes, parent, kids, bone, objects, bodies, names, skins, binds, worn, rows, fps: sc.fps, start: sc.frame_start as f64, space,
		mats: Default::default(), looks: Prim::new("Scope", "Materials"), taken: Default::default(), files: vec![], pictures: Default::default(), folder, shapes: Default::default(), report,
	};
	if clips.len() > 1 {
		o.report.notes.push(format!("a USD file has one time line, so only '{}' was written of {} clips", clips[0]["name"].as_str().unwrap_or(""), clips.len()));
		o.report.animations = 1;
	}
	let mut root = Prim::new("Xform", "root");
	// everything stands in it with Z up and it turns that; the mark tells other programs and us that it is only a wrapper
	root.set("float3", "xformOp:rotateXYZ", three(Vec3::new(-90.0, 0.0, 0.0)));
	root.uniform("token[]", "xformOpOrder", words(["xformOp:rotateXYZ"]));
	root.meta.push(("customData".into(), V::Dict(vec![(super::MAKER.into(), V::Dict(vec![("generated".into(), V::Bool(true))]))])));
	let mut taken = Taken::default();
	taken.name("Materials");
	let tops: Vec<usize> = (0..n).filter(|i| o.parent[*i].is_none() && o.nodes[*i].get("skin").is_none()).collect();
	for i in tops {
		let p = o.node(i, "/root", &mut taken, false)?;
		root.kids.push(p);
	}
	if set.lights && let Some(d) = o.dome(&mut taken)? {
		root.kids.push(d);
	}
	if !o.looks.kids.is_empty() {
		root.kids.push(std::mem::take(&mut o.looks));
	}
	let mut l = Layer { meta: vec![("defaultPrim".into(), word("root")), ("documentation".into(), word(format!("{} v{}", r3d_core::APP_NAME, r3d_core::VERSION))), ("metersPerUnit".into(), V::Num(1.0)), ("upAxis".into(), word("Y"))], prims: vec![root] };
	if set.animation && !clips.is_empty() || sc.frame_end > sc.frame_start {
		for (k, v) in [("startTimeCode", sc.frame_start as f64), ("endTimeCode", sc.frame_end as f64), ("timeCodesPerSecond", sc.fps), ("framesPerSecond", sc.fps)] {
			l.meta.push((k.into(), V::Num(v)));
		}
	}
	l.meta.sort_by(|a, b| a.0.cmp(&b.0));
	let Out { files, report, .. } = o;
	match kind.as_str() {
		"usdz" => {
			let mut all = vec![(format!("{}.usdc", plain(&stem)), bin::print(&l)?)];
			all.extend(files);
			crate::common::write(path, &pack::print(&all)?)?;
		}
		k => {
			for (name, b) in files {
				crate::common::write(&path.with_file_name("").join(name), &b)?;
			}
			let b = if k == "usda" { text::print(&l).into_bytes() } else { bin::print(&l)? };
			crate::common::write(path, &b)?;
		}
	}
	Ok(report)
}

/// The two keys round a moment and how far it is between them.
fn between(t: &[f32], s: f32) -> (usize, usize, f32) {
	let k = t.partition_point(|x| *x <= s + 1e-5);
	if k == 0 {
		return (0, 0, 0.0);
	}
	let k = k - 1;
	if k + 1 >= t.len() { (k, k, 0.0) } else { (k, k + 1, ((s - t[k]) / (t[k + 1] - t[k]).max(1e-9)).clamp(0.0, 1.0)) }
}
fn compose((t, q, s): Trs) -> Mat4 {
	Mat4::from_scale_rotation_translation(s, q, t)
}
impl Out<'_> {
	fn still(&self, i: usize) -> Trs {
		let v = |k: &str| self.nodes[i][k].as_array().map(|a| a.iter().filter_map(|v| v.as_f64()).map(|v| v as f32).collect::<Vec<_>>());
		(v("translation").map_or(Vec3::ZERO, |v| Vec3::from_slice(&v)), v("rotation").map_or(Quat::IDENTITY, |v| Quat::from_slice(&v)), v("scale").map_or(Vec3::ONE, |v| Vec3::from_slice(&v)))
	}
	fn row(&self, i: usize, what: &str) -> Option<&Row> {
		self.rows.iter().find(|r| r.node == i && r.what == what)
	}
	fn place(&self, i: usize, s: f32) -> Trs {
		let (t, q, k) = self.still(i);
		let v = |what: &str, or: Vec3| self.row(i, what).map_or(or, |r| { let (a, b, x) = between(&r.t, s); Vec3::from_slice(&r.v[a * 3..]).lerp(Vec3::from_slice(&r.v[b * 3..]), x) });
		let q = self.row(i, "rotation").map_or(q, |r| { let (a, b, x) = between(&r.t, s); Quat::from_slice(&r.v[a * 4..]).slerp(Quat::from_slice(&r.v[b * 4..]), x) });
		(v("translation", t), q, v("scale", k))
	}
	/// Moments at which one of these nodes has a key.
	fn moments(&self, of: impl Fn(usize) -> bool) -> Vec<f32> {
		let mut t: Vec<f32> = self.rows.iter().filter(|r| r.what != "weights" && of(r.node)).flat_map(|r| r.t.iter().copied()).collect();
		t.sort_by(f32::total_cmp);
		t.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
		t
	}
	fn code(&self, s: f32) -> f64 {
		let f = self.start + s as f64 * self.fps;
		if (f - f.round()).abs() < 1e-3 { f.round() } else { f }
	}
	fn ops(&self, p: &mut Prim, i: usize) {
		let (t, q, s) = self.still(i);
		let quat = |q: Quat| V::Tuple(q.normalize().to_array().map(|v| v as f64).to_vec());
		let mut order = Vec::new();
		for (what, ty, name, v, idle) in [("translation", "double3", "xformOp:translate", three(t), t == Vec3::ZERO), ("rotation", "quatf", "xformOp:orient", quat(q), q.w.abs() >= 1.0 - 1e-7), ("scale", "float3", "xformOp:scale", three(s), s == Vec3::ONE)] {
			let row = self.row(i, what);
			if row.is_none() && idle {
				continue;
			}
			order.push(name);
			let a = p.set(ty, name, v);
			if let Some(r) = row {
				a.value = None;
				a.samples = r.t.iter().enumerate().map(|(k, t)| (self.code(*t), if what == "rotation" { quat(Quat::from_slice(&r.v[k * 4..])) } else { three(Vec3::from_slice(&r.v[k * 3..])) })).collect();
			}
		}
		if !order.is_empty() {
			p.uniform("token[]", "xformOpOrder", words(order));
		}
	}
	fn node(&mut self, i: usize, up: &str, taken: &mut Taken, skel: bool) -> Result<Prim> {
		let doc = self.doc;
		let title = self.nodes[i]["name"].as_str().unwrap_or("Object").to_string();
		let x = self.objects[i].and_then(|o| doc.objects.get(o));
		let data = x.and_then(|x| x.data);
		let mesh = self.nodes[i]["mesh"].as_u64().map(|m| m as usize);
		let rig = data.and_then(|d| d.id::<Armature>()).filter(|_| self.kids[i].iter().any(|k| self.bone[*k]));
		let keys = mesh.is_some_and(|m| !self.bodies[m].keys.is_empty()) && self.nodes[i].get("skin").is_none();
		let root = !skel && (rig.is_some() || keys);
		let mut p = named(if root { "SkelRoot" } else { "Xform" }, &title, taken);
		let path = format!("{up}/{}", p.name);
		// a mesh with a skeleton stands where the skeleton stands
		if self.nodes[i].get("skin").is_none() {
			let hangs = self.parent[i].is_some_and(|p| self.bone[p]);
			if hangs { self.on_bone(&mut p, i) } else { self.ops(&mut p, i) }
		}
		for (k, v) in self.nodes[i]["extras"].as_object().into_iter().flatten() {
			let (ty, v) = match v {
				Json::Bool(b) => ("bool", V::Bool(*b)),
				Json::Number(n) if n.is_i64() => ("int", V::Int(n.as_i64().unwrap_or(0))),
				Json::Number(n) => ("double", V::Num(n.as_f64().unwrap_or(0.0))),
				v => ("string", word(v.as_str().map_or_else(|| v.to_string(), String::from))),
			};
			let k = k.split(':').map(plain).collect::<Vec<_>>().join(":");
			p.set(ty, &format!("userProperties:{k}"), v).custom = true;
		}
		let mut own = Taken::default();
		let skel = skel || root;
		if let Some(a) = rig {
			let s = self.skeleton(i, a, &path, &mut own)?;
			p.kids.push(s);
			for m in self.worn.get(&i).cloned().unwrap_or_default() {
				let k = self.node(m, &path, &mut own, true)?;
				p.kids.push(k);
			}
			// what is parented to a bone
			let mut below: Vec<usize> = self.kids[i].iter().copied().filter(|k| self.bone[*k]).collect();
			while let Some(b) = below.pop() {
				for k in self.kids[b].clone() {
					if self.bone[k] { below.push(k) } else {
						let k = self.node(k, &path, &mut own, true)?;
						p.kids.push(k);
					}
				}
			}
		}
		if let Some(m) = mesh {
			let k = self.mesh(i, m, &path, &mut own, keys)?;
			p.kids.extend(k);
		}
		if let Some(l) = data.and_then(|d| d.id::<Light>()).and_then(|l| doc.lights.get(l)) {
			let mut k = self.light(l, &mut own);
			self.sampled(&mut k, data.unwrap());
			p.kids.push(k);
		}
		if let Some(c) = data.and_then(|d| d.id::<Camera>()).and_then(|c| doc.cameras.get(c)) {
			let mut k = self.camera(c, &mut own);
			self.sampled(&mut k, data.unwrap());
			p.kids.push(k);
		}
		let rest: Vec<usize> = self.kids[i].iter().copied().filter(|k| !self.bone[*k]).collect();
		for k in rest {
			let k = self.node(k, &path, &mut own, skel)?;
			p.kids.push(k);
		}
		Ok(p)
	}
	/// There is no parenting to bones, so the place of the bone goes into the place of the object.
	fn on_bone(&self, p: &mut Prim, i: usize) {
		let chain: Vec<usize> = std::iter::successors(Some(i), |k| self.parent[*k].filter(|p| self.bone[*p])).collect();
		let whole = |s: f32| chain.iter().fold(Mat4::IDENTITY, |m, k| compose(self.place(*k, s)) * m);
		let t = self.moments(|n| chain.contains(&n));
		let a = p.set("matrix4d", "xformOp:transform", matrix(whole(t.first().copied().unwrap_or(0.0))));
		if t.len() > 1 {
			a.value = None;
			a.samples = t.iter().map(|t| (self.code(*t), matrix(whole(*t)))).collect();
		}
		p.uniform("token[]", "xformOpOrder", words(["xformOp:transform"]));
	}

	// ---- skeletons
	/// Bones below an armature, parents first, and their names as paths.
	fn joints(&self, i: usize) -> (Vec<usize>, Vec<String>) {
		let (mut l, mut names) = (Vec::new(), Vec::new());
		let mut todo: Vec<(usize, String)> = self.kids[i].iter().rev().filter(|k| self.bone[**k]).map(|k| (*k, String::new())).collect();
		let mut taken = Taken::default();
		while let Some((b, up)) = todo.pop() {
			let n = format!("{up}{}", taken.name(self.nodes[b]["name"].as_str().unwrap_or("Bone")));
			todo.extend(self.kids[b].iter().rev().filter(|k| self.bone[**k]).map(|k| (*k, format!("{n}/"))));
			l.push(b);
			names.push(n);
		}
		(l, names)
	}
	/// Where every bone is at rest, in the space of the armature and the axes of the file.
	fn rest(&self, i: usize, a: Id<Armature>, l: &[usize]) -> Vec<Mat4> {
		let c = self.space.basis();
		let arm = self.doc.armatures.get(a);
		let _ = i;
		l.iter().map(|b| arm.and_then(|a| a.bones.iter().find(|x| self.nodes[*b]["name"] == x.name.as_str())).map_or(Mat4::IDENTITY, |b| c.inverse() * b.rest() * c)).collect()
	}
	fn skeleton(&mut self, i: usize, a: Id<Armature>, path: &str, taken: &mut Taken) -> Result<Prim> {
		let (l, names) = self.joints(i);
		let rest = self.rest(i, a, &l);
		let title = self.doc.armatures.get(a).map_or("Skel", |a| &a.name).to_string();
		let mut p = named("Skeleton", &title, taken);
		apis(&mut p, &["SkelBindingAPI"]);
		let at = format!("{path}/{}", p.name);
		let up: Vec<Option<usize>> = l.iter().map(|b| self.parent[*b].and_then(|p| l.iter().position(|x| *x == p))).collect();
		p.uniform("token[]", "joints", words(names.clone()));
		p.uniform("matrix4d[]", "bindTransforms", floats(rest.iter().flat_map(|m| m.to_cols_array()).collect(), 16));
		p.uniform("matrix4d[]", "restTransforms", floats((0..l.len()).flat_map(|k| (up[k].map_or(Mat4::IDENTITY, |u| rest[u].inverse()) * rest[k]).to_cols_array()).collect(), 16));
		// ---- movement, or the pose as it is
		let t = self.moments(|n| l.contains(&n));
		let shapes: Vec<usize> = self.worn.get(&i).into_iter().flatten().copied().filter(|m| self.nodes[*m]["mesh"].as_u64().is_some_and(|b| !self.bodies[b as usize].keys.is_empty())).collect();
		let posed = !t.is_empty() || !self.set.animation;
		if posed || !shapes.is_empty() {
			let mut anim = Prim::new("SkelAnimation", "Anim");
			if posed {
				anim.uniform("token[]", "joints", words(names));
				type Part = fn(Trs) -> Vec<f32>;
				let parts: [(&str, &str, u8, Part); 3] = [("float3[]", "translations", 3, |p| p.0.to_array().to_vec()), ("quatf[]", "rotations", 4, |p| p.1.normalize().to_array().to_vec()), ("half3[]", "scales", 3, |p| p.2.to_array().to_vec())];
				for (ty, name, n, f) in parts {
					let get = |s: f32| floats(l.iter().flat_map(|b| f(self.place(*b, s))).collect(), n);
					let first = get(t.first().copied().unwrap_or(0.0));
					let a = anim.set(ty, name, first.clone());
					let all: Vec<(f64, V)> = t.iter().map(|t| (self.code(*t), get(*t))).collect();
					if all.iter().any(|x| x.1 != first) {
						a.value = None;
						a.samples = all;
					}
				}
			}
			self.shape_weights(&mut anim, &shapes);
			p.rel("skel:animationSource", [format!("{at}/Anim")]);
			p.kids.push(anim);
		}
		Ok(p)
	}
	/// Name of a shape key in the animation. Two meshes on one skeleton may have keys of the same name.
	fn key(&self, node: usize, k: usize) -> String {
		let m = self.nodes[node]["mesh"].as_u64().unwrap_or(0) as usize;
		let own = plain(&self.bodies[m].keys[k].0);
		let others = self.worn.values().find(|l| l.contains(&node)).map_or(0, |l| l.iter().filter(|n| self.nodes[**n]["mesh"].as_u64().is_some_and(|m| !self.bodies[m as usize].keys.is_empty())).count());
		if others < 2 { own } else { format!("{}_{own}", plain(self.nodes[node]["name"].as_str().unwrap_or("Mesh"))) }
	}
	fn shape_weights(&self, anim: &mut Prim, nodes: &[usize]) {
		if nodes.is_empty() {
			return;
		}
		let count = |n: &usize| self.bodies[self.nodes[*n]["mesh"].as_u64().unwrap() as usize].keys.len();
		anim.uniform("token[]", "blendShapes", words(nodes.iter().flat_map(|n| (0..count(n)).map(|k| self.key(*n, k)))));
		let mut t: Vec<f32> = nodes.iter().filter_map(|n| self.row(*n, "weights")).flat_map(|r| r.t.iter().copied()).collect();
		t.sort_by(f32::total_cmp);
		t.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
		let get = |s: f32| -> V {
			floats(nodes.iter().flat_map(|n| {
				let c = count(n);
				let still = &self.bodies[self.nodes[*n]["mesh"].as_u64().unwrap() as usize].keys;
				let r = self.row(*n, "weights").map(|r| (r, between(&r.t, s)));
				(0..c).map(move |k| r.map_or(still[k].1, |(r, (a, b, x))| r.v[a * c + k] + (r.v[b * c + k] - r.v[a * c + k]) * x)).collect::<Vec<_>>()
			}).collect(), 1)
		};
		let a = anim.set("float[]", "blendShapeWeights", get(0.0));
		if t.len() > 1 {
			a.value = None;
			a.samples = t.iter().map(|t| (self.code(*t), get(*t))).collect();
		}
	}

	// ---- meshes
	fn mesh(&mut self, i: usize, m: usize, up: &str, taken: &mut Taken, keys: bool) -> Result<Vec<Prim>> {
		let title = self.names[m].clone();
		let mut p = match self.shapes.get(&m) {
			// used again: the numbers are shared
			Some(p) => Prim { name: taken.name(&title), ..p.clone() },
			None => {
				let mut p = named("Mesh", &title, taken);
				self.faces(&mut p, m)?;
				self.shapes.insert(m, p.clone());
				p
			}
		};
		let path = format!("{up}/{}", p.name);
		let mut more = Vec::new();
		let mut schemas = Vec::new();
		if p.prop("material:binding").is_some() || p.kids.iter().any(|k| k.kind == "GeomSubset") {
			schemas.push("MaterialBindingAPI");
		}
		// ---- weights
		if let Some(s) = self.nodes[i]["skin"].as_u64().map(|s| s as usize) {
			schemas.push("SkelBindingAPI");
			let rig = self.skins[s]["skeleton"].as_u64().context("a skin without a skeleton")? as usize;
			let a = self.objects[rig].and_then(|o| self.doc.objects.get(o)).and_then(|o| o.data_id::<Armature>()).context("a skin without an armature")?;
			let (l, _) = self.joints(rig);
			let rest = self.rest(rig, a, &l);
			let used: Vec<usize> = self.skins[s]["joints"].as_array().into_iter().flatten().filter_map(|j| j.as_u64()).map(|j| l.iter().position(|x| *x == j as usize).unwrap_or(0)).collect();
			let b = &self.bodies[m];
			let n = b.mesh.verts();
			let groups: Vec<(usize, &[f32])> = b.joints.iter().filter_map(|(g, j)| Some((used[*j as usize], &b.mesh.group(g)?[..]))).collect();
			// the joint for what no bone holds
			let neutral = (0..used.len()).find(|k| b.joints.iter().all(|j| j.1 as usize != *k)).map_or(0, |k| used[k]);
			let mut l: Vec<Vec<(f32, usize)>> = (0..n).map(|v| {
				let mut l: Vec<(f32, usize)> = groups.iter().map(|(j, g)| (g[v], *j)).filter(|x| x.0 > 1e-5).collect();
				l.sort_by(|a, b| b.0.total_cmp(&a.0));
				l.truncate(8);
				let sum: f32 = l.iter().map(|x| x.0).sum();
				l.iter_mut().for_each(|x| x.0 /= sum);
				if l.is_empty() {
					l.push((1.0, neutral));
				}
				l
			}).collect();
			let each = l.iter().map(Vec::len).max().unwrap_or(1);
			l.iter_mut().for_each(|x| x.resize(each, (0.0, 0)));
			let size = |p: &mut super::Prop| {
				p.with("elementSize", V::Int(each as i64)).with("interpolation", word("vertex"));
			};
			size(p.set("int[]", "primvars:skel:jointIndices", ints(l.iter().flatten().map(|x| x.1 as i32).collect())));
			size(p.set("float[]", "primvars:skel:jointWeights", floats(l.iter().flatten().map(|x| x.0).collect(), 1)));
			p.set("matrix4d", "primvars:skel:geomBindTransform", matrix(rest[used[0]] * self.binds[s][0]));
			let skel = up.rsplit_once('/').map_or("", |x| x.0);
			let name = self.doc.armatures.get(a).map_or("Skel", |a| &a.name).to_string();
			p.rel("skel:skeleton", [format!("{skel}/{}", plain(&name))]);
		} else if keys {
			schemas.push("SkelBindingAPI");
			// shapes only move with a skeleton, so there is one that does nothing
			let mut s = Prim::new("Skeleton", &taken.name("Skel"));
			apis(&mut s, &["SkelBindingAPI"]);
			let one = || floats(Mat4::IDENTITY.to_cols_array().to_vec(), 16);
			s.uniform("token[]", "joints", words(["joint1"]));
			s.uniform("matrix4d[]", "bindTransforms", one());
			s.uniform("matrix4d[]", "restTransforms", one());
			let mut a = Prim::new("SkelAnimation", "Anim");
			self.shape_weights(&mut a, &[i]);
			s.rel("skel:animationSource", [format!("{up}/{}/Anim", s.name)]);
			s.kids.push(a);
			p.rel("skel:skeleton", [format!("{up}/{}", s.name)]);
			more.push(s);
		}
		let b = &self.bodies[m];
		if !b.keys.is_empty() {
			let mut own = Taken::default();
			p.kids.iter().for_each(|k| drop(own.name(&k.name)));
			let mut to = Vec::new();
			for (key, _, d) in &b.keys {
				let mut k = named("BlendShape", key, &mut own);
				let at: Vec<i32> = (0..d.len()).filter(|k| d[*k].length() > 1e-9).map(|k| k as i32).collect();
				k.uniform("vector3f[]", "offsets", floats(at.iter().flat_map(|v| self.to_file(d[*v as usize]).to_array()).collect(), 3));
				k.uniform("int[]", "pointIndices", ints(at));
				to.push(format!("{path}/{}", k.name));
				p.kids.push(k);
			}
			p.uniform("token[]", "skel:blendShapes", words((0..b.keys.len()).map(|k| self.key(i, k))));
			p.rel("skel:blendShapeTargets", to);
		}
		apis(&mut p, &schemas);
		more.push(p);
		Ok(more)
	}
	fn to_file(&self, p: Vec3) -> Vec3 {
		self.space.to_file(p)
	}
	fn faces(&mut self, p: &mut Prim, m: usize) -> Result<()> {
		let b = &self.bodies[m];
		let x = &b.mesh;
		let pts: Vec<Vec3> = x.positions.iter().map(|v| self.to_file(*v)).collect();
		let (lo, hi) = pts.iter().fold((Vec3::MAX, Vec3::MIN), |a, v| (a.0.min(*v), a.1.max(*v)));
		if !pts.is_empty() {
			p.set("float3[]", "extent", floats([lo.to_array(), hi.to_array()].concat(), 3));
		}
		p.set("int[]", "faceVertexCounts", ints((0..x.faces()).map(|f| x.face_range(f).len() as i32).collect()));
		p.set("int[]", "faceVertexIndices", ints(x.corner_verts.iter().map(|v| *v as i32).collect()));
		p.set("point3f[]", "points", floats(pts.iter().flat_map(|v| v.to_array()).collect(), 3));
		// ---- normals: one per point when all corners of it agree
		let turn = |v: Vec3| self.space.back(v);
		let mut per: Vec<Option<Vec3>> = vec![None; x.verts()];
		let even = x.corner_verts.iter().zip(&b.normals).all(|(v, n)| per[*v as usize].get_or_insert(*n).distance_squared(*n) < 1e-10);
		let l: Vec<f32> = if even { per.iter().flat_map(|n| turn(n.unwrap_or(Vec3::Z)).to_array()).collect() } else { b.normals.iter().flat_map(|n| turn(*n).to_array()).collect() };
		p.set("normal3f[]", "normals", floats(l, 3)).with("interpolation", word(if even { "vertex" } else { "faceVarying" }));
		// ---- maps
		let mut names = x.uv_names();
		if let Some(k) = names.iter().position(|n| *n == x.active_uv) {
			names[..=k].rotate_right(1);
		}
		for (k, name) in names.iter().enumerate() {
			let Some(u) = x.vec2s(name).filter(|u| u.len() == x.corners()) else { continue };
			let mut seen: FxHashMap<[u32; 2], i32> = FxHashMap::default();
			let mut all: Vec<f32> = Vec::new();
			let index: Vec<i32> = u.iter().map(|v| *seen.entry((*v + 0.0).to_array().map(f32::to_bits)).or_insert_with(|| {
				all.extend([v.x, v.y]);
				all.len() as i32 / 2 - 1
			})).collect();
			let n = format!("primvars:{}", if k == 0 { "st".to_string() } else { plain(name) });
			p.set("texCoord2f[]", &n, floats(all, 2)).with("interpolation", word("faceVarying"));
			p.set("int[]", &format!("{n}:indices"), ints(index));
		}
		// ---- colours
		let c = if x.active_color.is_empty() { attr::COLOR } else { &x.active_color };
		if let Some(a) = x.attrs.get(c).filter(|a| matches!(a.domain, Domain::Corner | Domain::Vertex)) {
			let n = if a.domain == Domain::Corner { x.corners() } else { x.verts() };
			let l: Vec<Vec4> = (0..n).map(|k| a.data.get4(k)).collect();
			let how = word(if a.domain == Domain::Corner { "faceVarying" } else { "vertex" });
			p.set("color3f[]", "primvars:displayColor", floats(l.iter().flat_map(|c| [c.x, c.y, c.z]).collect(), 3)).with("interpolation", how.clone());
			if l.iter().any(|c| c.w < 1.0) {
				p.set("float[]", "primvars:displayOpacity", floats(l.iter().map(|c| c.w).collect(), 1)).with("interpolation", how);
			}
		}
		// ---- creases
		if let Some(c) = x.floats(attr::CREASE).filter(|c| c.iter().any(|v| *v > 0.0)) {
			let l: Vec<(usize, f32)> = c.iter().copied().enumerate().filter(|c| c.1 > 0.0).collect();
			p.set("int[]", "creaseIndices", ints(l.iter().flat_map(|e| x.edges[e.0].map(|v| v as i32)).collect()));
			p.set("int[]", "creaseLengths", ints(vec![2; l.len()]));
			p.set("float[]", "creaseSharpnesses", floats(l.iter().map(|e| e.1 * e.1 * 10.0).collect(), 1));
		}
		p.uniform("token", "subdivisionScheme", word("none"));
		// ---- surfaces
		let slots = x.ints(attr::MATERIAL).map(|s| s.to_vec());
		let mats = b.materials.clone();
		let faces = x.faces();
		let used: Vec<usize> = slots.as_ref().map_or(vec![0], |s| {
			let mut l: Vec<usize> = s.iter().map(|s| (*s).max(0) as usize).collect();
			l.sort_unstable();
			l.dedup();
			l
		});
		let of = |k: usize| mats.get(k).or(mats.first()).copied().flatten().filter(|m| *m != Id::NONE);
		let mut double = true;
		if let [k] = used[..] {
			if let Some(id) = of(k) {
				let to = self.surface(id)?;
				double = self.doc.materials.get(id).is_none_or(|m| !m.backface_culling);
				p.rel("material:binding", [to]);
			}
		} else {
			p.uniform("token", "subsetFamily:materialBind:familyType", word("partition"));
			let mut taken = Taken::default();
			for k in used {
				let id = of(k);
				let title = id.and_then(|i| self.doc.materials.get(i)).map_or("Part".to_string(), |m| m.name.clone());
				let mut s = Prim::new("GeomSubset", &taken.name(&title));
				s.uniform("token", "elementType", word("face"));
				s.uniform("token", "familyName", word("materialBind"));
				s.set("int[]", "indices", ints((0..faces).filter(|f| slots.as_ref().is_some_and(|s| s[*f].max(0) as usize == k)).map(|f| f as i32).collect()));
				if let Some(id) = id {
					apis(&mut s, &["MaterialBindingAPI"]);
					let to = self.surface(id)?;
					s.rel("material:binding", [to]);
				}
				p.kids.push(s);
			}
		}
		p.uniform("bool", "doubleSided", V::Bool(double));
		Ok(())
	}

	// ---- surfaces
	fn surface(&mut self, id: Id<Material>) -> Result<String> {
		if let Some(p) = self.mats.get(&id) {
			return Ok(p.clone());
		}
		let l: Look = look_of(self.doc, id);
		let mut p = named("Material", &l.name, &mut self.taken);
		let path = format!("/root/Materials/{}", p.name);
		p.link("token", "outputs:surface", format!("{path}/Surface.outputs:surface"));
		let mut s = Prim::new("Shader", "Surface");
		s.uniform("token", "info:id", word("UsdPreviewSurface"));
		let mut more: Vec<Prim> = Vec::new();
		let num = |v: f32| V::Num(v as f64);
		let glow = l.emission * l.emission_strength;
		let table: [(&str, &str, &str, V, Vec4, bool); 9] = [
			("Base Color", "color3f", "diffuseColor", three(l.base.truncate()), Vec4::ONE, true),
			("Metallic", "float", "metallic", num(l.metallic), Vec4::ONE, true),
			("Roughness", "float", "roughness", num(l.roughness), Vec4::ONE, true),
			("Emission Color", "color3f", "emissiveColor", three(glow), Vec3::splat(l.emission_strength).extend(1.0), glow != Vec3::ZERO),
			("Alpha", "float", "opacity", num(l.base.w), Vec4::ONE, true),
			("Coat Weight", "float", "clearcoat", num(l.coat), Vec4::ONE, l.coat > 0.0),
			("Coat Roughness", "float", "clearcoatRoughness", num(l.coat_roughness), Vec4::ONE, l.coat > 0.0),
			("Normal", "normal3f", "normal", V::None, Vec4::ONE, false),
			("IOR", "float", "ior", num(l.ior), Vec4::ONE, true),
		];
		for (input, ty, name, v, gain, said) in table {
			let full = format!("inputs:{name}");
			let Some(m) = l.maps.iter().find(|m| m.input == input) else {
				if said {
					s.set(ty, &full, v);
				}
				continue;
			};
			let Some(i) = self.doc.images.get(m.image) else { continue };
			let key = format!("{}", m.image.idx);
			let file = match self.pictures.get(&key) {
				Some(f) => f.clone(),
				None => {
					let (w, h, rgba) = match pixels(i) {
						Ok(p) => p,
						Err(e) => {
							self.report.notes.push(format!("{e:#}"));
							s.set(ty, &full, v);
							continue;
						}
					};
					let (w, h, rgba) = smaller(w, h, rgba, self.set.max_picture)?;
					let stem = i.name.rsplit_once('.').map_or(i.name.as_str(), |s| s.0);
					let mut f = format!("{}/{}.png", self.folder, plain(stem));
					let mut k = 1;
					while self.files.iter().any(|x| x.0 == f) {
						f = format!("{}/{}_{k}.png", self.folder, plain(stem));
						k += 1;
					}
					self.files.push((f.clone(), png(w, h, &rgba)?));
					self.pictures.insert(key, f.clone());
					f
				}
			};
			// ---- picture, its place, its map
			let color = matches!(input, "Base Color" | "Emission Color");
			let mut t = Prim::new("Shader", &format!("{name}_picture"));
			t.uniform("token", "info:id", word("UsdUVTexture"));
			t.set("asset", "inputs:file", V::Asset(if self.folder == "textures" { file } else { format!("./{file}") }));
			t.set("token", "inputs:sourceColorSpace", word(if color { "sRGB" } else { "raw" }));
			let wrap = match m.extension { "extend" => "clamp", "mirror" => "mirror", _ => "repeat" };
			t.set("token", "inputs:wrapS", word(wrap));
			t.set("token", "inputs:wrapT", word(wrap));
			let four = |v: Vec4| V::Tuple(v.to_array().map(|v| v as f64).to_vec());
			if input == "Normal" {
				let k = l.normal_strength;
				t.set("float4", "inputs:scale", four(Vec4::new(2.0 * k, 2.0 * k, 2.0, 1.0)));
				t.set("float4", "inputs:bias", four(Vec4::new(-k, -k, -1.0, 0.0)));
			} else if m.factor * gain != Vec4::ONE {
				t.set("float4", "inputs:scale", four(m.factor * gain));
			}
			let reader = format!("{name}_map");
			let mut r = Prim::new("Shader", &reader);
			r.uniform("token", "info:id", word("UsdPrimvarReader_float2"));
			r.set("string", "inputs:varname", word(if m.uv.is_empty() { "st".to_string() } else { plain(&m.uv) }));
			r.set("float2", "outputs:result", V::None).value = None;
			let mut from = format!("{path}/{reader}.outputs:result");
			if m.scale != glam::Vec2::ONE || m.offset != glam::Vec2::ZERO || m.rotation != 0.0 {
				let n = format!("{name}_place");
				let mut x = Prim::new("Shader", &n);
				let two = |v: glam::Vec2| V::Tuple(vec![v.x as f64, v.y as f64]);
				x.uniform("token", "info:id", word("UsdTransform2d"));
				x.link("float2", "inputs:in", from);
				x.set("float", "inputs:rotation", num(m.rotation.to_degrees()));
				x.set("float2", "inputs:scale", two(m.scale));
				x.set("float2", "inputs:translation", two(m.offset));
				x.set("float2", "outputs:result", V::None).value = None;
				from = format!("{path}/{n}.outputs:result");
				more.push(x);
			}
			t.link("float2", "inputs:st", from);
			let out = match (m.channel, input) { ("", "Base Color" | "Emission Color" | "Normal") => "rgb", ("", "Alpha") => "a", ("", _) => "r", (c, _) => c };
			t.set(if out == "rgb" { "float3" } else { "float" }, &format!("outputs:{out}"), V::None).value = None;
			s.link(ty, &full, format!("{path}/{}.outputs:{out}", t.name));
			more.extend([t, r]);
		}
		// colours painted on the mesh
		if l.vertex_color && !l.maps.iter().any(|m| m.input == "Base Color") {
			let mut r = Prim::new("Shader", "paint");
			r.uniform("token", "info:id", word("UsdPrimvarReader_float3"));
			r.set("string", "inputs:varname", word("displayColor"));
			r.set("float3", "outputs:result", V::None).value = None;
			s.props.retain(|p| p.name != "inputs:diffuseColor");
			s.link("color3f", "inputs:diffuseColor", format!("{path}/paint.outputs:result"));
			more.push(r);
		}
		if let Some(c) = l.clip {
			s.set("float", "inputs:opacityThreshold", num(c));
		}
		s.set("token", "outputs:surface", V::None).value = None;
		p.kids.push(s);
		p.kids.extend(more);
		self.looks.kids.push(p);
		self.mats.insert(id, path.clone());
		Ok(path)
	}

	// ---- lights and cameras
	fn light(&self, l: &Light, taken: &mut Taken) -> Prim {
		let k = 1.0 / self.space.scale as f64;
		let card = matches!(l.kind, LightKind::Area | LightKind::Card);
		let kind = match l.kind { LightKind::Sun => "DistantLight", LightKind::Area | LightKind::Card => if l.shape == AreaShape::Disk { "DiskLight" } else { "RectLight" }, _ => "SphereLight" };
		let mut p = named(kind, &l.name, taken);
		if l.kind == LightKind::Spot {
			apis(&mut p, &["ShapingAPI"]);
		}
		let num = |v: f64| V::Num(v);
		p.set("bool", "inputs:normalize", V::Bool(true));
		let pi = std::f64::consts::PI;
		let mut i = l.power as f64;
		if l.kind == LightKind::Card {
			// a card is told by its brightness
			i *= (l.size_x * l.size_y) as f64 * k * k;
		} else if l.kind != LightKind::Sun {
			i *= k * k / pi;
		}
		p.set("float", "inputs:intensity", num(i));
		if l.exposure != 0.0 {
			p.set("float", "inputs:exposure", num(l.exposure as f64));
		}
		p.set("color3f", "inputs:color", three(l.color));
		if l.use_temperature {
			p.set("bool", "inputs:enableColorTemperature", V::Bool(true));
			p.set("float", "inputs:colorTemperature", num(l.temperature as f64));
		}
		if card && kind == "DiskLight" {
			p.set("float", "inputs:radius", num(l.size_x as f64 * 0.5 * k));
		} else if card {
			p.set("float", "inputs:width", num(l.size_x as f64 * k));
			p.set("float", "inputs:height", num(l.size_y as f64 * k));
		} else if l.kind == LightKind::Sun {
			p.set("float", "inputs:angle", num(l.angle.to_degrees() as f64));
		} else {
			p.set("float", "inputs:radius", num(l.radius as f64 * k));
			if l.radius <= 0.0 {
				p.set("bool", "treatAsPoint", V::Bool(true));
			}
		}
		if l.kind == LightKind::Spot {
			p.set("float", "inputs:shaping:cone:angle", num(l.spot_size.to_degrees() as f64 * 0.5));
			p.set("float", "inputs:shaping:cone:softness", num(l.spot_blend as f64));
		}
		p
	}
	fn camera(&self, c: &Camera, taken: &mut Taken) -> Prim {
		let r = &self.doc.active_scene().render;
		let k = 1.0 / self.space.scale as f64;
		let mut p = named("Camera", &c.name, taken);
		let a = r.width as f64 / r.height.max(1) as f64;
		// lens and film in tenths of a metre
		let w = c.sensor_width as f64 * 0.01;
		let flat = c.kind == CameraKind::Orthographic;
		let (w, h) = if flat { let w = c.ortho_scale as f64 * k * 10.0; (w, w / a.max(1e-6)) } else { (w, w / a.max(1e-6)) };
		p.set("float2", "clippingRange", V::Tuple(vec![c.clip_start as f64 * k, c.clip_end as f64 * k]));
		p.set("float", "focalLength", V::Num(c.lens as f64 * 0.01));
		if c.dof.enabled {
			p.set("float", "focusDistance", V::Num(c.dof.distance as f64 * k));
			p.set("float", "fStop", V::Num(c.dof.fstop as f64));
		}
		p.set("float", "horizontalAperture", V::Num(w));
		p.set("float", "verticalAperture", V::Num(h));
		if c.shift != glam::Vec2::ZERO {
			p.set("float", "horizontalApertureOffset", V::Num(c.shift.x as f64 * w));
			p.set("float", "verticalApertureOffset", V::Num(c.shift.y as f64 * w));
		}
		p.set("token", "projection", word(if flat { "orthographic" } else { "perspective" }));
		p
	}
	/// Keys on a lens or a lamp: every frame is looked at.
	fn sampled(&self, p: &mut Prim, data: DataRef) {
		let moving = self.doc.anim(data).is_some_and(|a| a.action != Id::NONE || !a.drivers.is_empty());
		if !moving || !self.set.animation {
			return;
		}
		let ev = r3d_eval::Evaluator::new();
		let (a, b) = { let s = self.doc.active_scene(); (s.frame_start, s.frame_end) };
		for f in a..=b {
			let d = ev.at(self.doc, f as f64);
			let mut t = Taken::default();
			let q = if let Some(c) = data.id::<Camera>().and_then(|c| d.cameras.get(c)) { self.camera(c, &mut t) } else if let Some(l) = data.id::<Light>().and_then(|l| d.lights.get(l)) { self.light(l, &mut t) } else { return };
			for x in &mut p.props {
				if let Some(v) = q.prop(&x.name).and_then(|x| x.value.clone()) {
					x.samples.push((f as f64, v));
				}
			}
		}
		for x in &mut p.props {
			if x.samples.windows(2).all(|w| w[0].1 == w[1].1) { x.samples.clear() } else { x.value = None }
		}
	}
	fn dome(&mut self, taken: &mut Taken) -> Result<Option<Prim>> {
		let Some(w) = self.doc.worlds.get(self.doc.active_scene().world) else { return Ok(None) };
		if !matches!(w.kind, WorldKind::Hdri | WorldKind::Color) {
			self.report.notes.push(format!("the light of the world '{}' cannot be written; only a colour or a picture can", w.name));
			return Ok(None);
		}
		let mut p = named("DomeLight", &w.name, taken);
		p.set("float", "inputs:intensity", V::Num(w.strength as f64));
		if w.kind == WorldKind::Color {
			p.set("color3f", "inputs:color", three(w.color));
			return Ok(Some(p));
		}
		let Some(i) = self.doc.images.get(w.image) else { return Ok(None) };
		let name = format!("{}/{}.hdr", self.folder, plain(i.name.rsplit_once('.').map_or(i.name.as_str(), |s| s.0)));
		let (iw, ih) = (i.width.max(1) as u32, i.height.max(1) as u32);
		let l: Vec<f32> = match &i.pixels {
			r3d_core::Pixels::F32(b) => b.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect(),
			_ => {
				let dec = |v: u8| { let v = v as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
				pixels(i)?.2.as_chunks::<4>().0.iter().flat_map(|p| [dec(p[0]), dec(p[1]), dec(p[2])]).collect()
			}
		};
		let mut b = Vec::new();
		image::codecs::hdr::HdrEncoder::new(&mut b).encode(&l.as_chunks::<3>().0.iter().map(|p| image::Rgb(*p)).collect::<Vec<_>>(), iw as usize, ih as usize)?;
		p.set("asset", "inputs:texture:file", V::Asset(if self.folder == "textures" { name.clone() } else { format!("./{name}") }));
		p.set("token", "inputs:texture:format", word("latlong"));
		p.set("float", "xformOp:rotateX", V::Num(90.0));
		p.set("float", "xformOp:rotateY", V::Num(90.0 + w.rotation.to_degrees() as f64));
		p.uniform("token[]", "xformOpOrder", words(["xformOp:rotateX", "xformOp:rotateY"]));
		self.files.push((name, b));
		Ok(Some(p))
	}
}
fn smaller(w: u32, h: u32, rgba: Vec<u8>, most: u32) -> Result<(u32, u32, Vec<u8>)> {
	if most == 0 || w.max(h) <= most {
		return Ok((w, h, rgba));
	}
	let k = most as f32 / w.max(h) as f32;
	let b = image::RgbaImage::from_raw(w, h, rgba).context("a picture with the wrong size")?;
	let b = image::imageops::resize(&b, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), image::imageops::FilterType::CatmullRom);
	Ok((b.width(), b.height(), b.into_raw()))
}
