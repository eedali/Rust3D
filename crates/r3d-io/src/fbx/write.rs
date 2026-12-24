//! Writes FBX 7.4 (binary): what game engines and other 3D programs read everywhere. Metres (the file says so), Y up.
use super::TICKS;
use super::file::{Node, Prop};
use crate::common::{Look, look_of, pixels, png};
use crate::glb::Glb;
use crate::gltf_out::{Package, Report, Settings, pack};
use anyhow::{Context, Result};
use glam::{EulerRot, Mat4, Quat, Vec3};
use r3d_core::{Camera, CameraKind, Document, Id, Light, LightKind, Material, Mesh, attr};
use rustc_hash::FxHashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

/// How long one metre is in the file; the file says so itself (`UnitScaleFactor`, centimetres in one unit).
/// Whole metres keep every scale at 1 in the programs that read it.
const METRE: f32 = 1.0;

fn p(name: &str, kind: &str, label: &str, flags: &str, v: impl IntoIterator<Item = Prop>) -> Node {
	let mut n = Node::of("P", name).with(kind).with(label).with(flags);
	n.props.extend(v);
	n
}
fn int(name: &str, v: i32) -> Node {
	p(name, "int", "Integer", "", [v.into()])
}
fn pick(name: &str, v: i32) -> Node {
	p(name, "enum", "", "", [v.into()])
}
fn yes(name: &str, v: bool) -> Node {
	p(name, "bool", "", "", [(v as i32).into()])
}
fn num(name: &str, v: f64) -> Node {
	p(name, "double", "Number", "", [v.into()])
}
fn value(name: &str, v: f64) -> Node {
	p(name, "Number", "", "A", [v.into()])
}
fn time(name: &str, v: i64) -> Node {
	p(name, "KTime", "Time", "", [v.into()])
}
fn three(name: &str, kind: &str, label: &str, v: [f64; 3]) -> Node {
	p(name, kind, label, if kind.starts_with("Vector") { "" } else { "A" }, v.map(Prop::from))
}
fn color(name: &str, c: Vec3) -> Node {
	three(name, "Color", "", c.to_array().map(|v| v as f64))
}
fn block(l: Vec<Node>) -> Node {
	Node { name: "Properties70".into(), props: vec![], kids: l }
}
fn d3(v: Vec3) -> [f64; 3] {
	v.to_array().map(|v| v as f64)
}
fn mat(m: Mat4) -> Vec<f64> {
	m.to_cols_array().map(|v| v as f64).to_vec()
}
/// Degrees about X, then Y, then Z.
fn angles(q: Quat) -> [f64; 3] {
	let (z, y, x) = q.as_dquat().to_euler(EulerRot::ZYX);
	[x.to_degrees(), y.to_degrees(), z.to_degrees()]
}
/// The same turn as `v`, written as close as possible to `to`.
fn near(v: [f64; 3], to: [f64; 3]) -> [f64; 3] {
	let wrap = |v: [f64; 3]| [0, 1, 2].map(|i| v[i] - ((v[i] - to[i]) / 360.0).round() * 360.0);
	let far = |v: [f64; 3]| (0..3).map(|i| (v[i] - to[i]).abs()).sum::<f64>();
	let (a, b) = (wrap(v), wrap([v[0] + 180.0, 180.0 - v[1], v[2] + 180.0]));
	if far(b) < far(a) { b } else { a }
}

struct Out {
	next: i64,
	objects: Vec<Node>,
	links: Vec<Node>,
	count: std::collections::BTreeMap<&'static str, i32>,
}
impl Out {
	fn object(&mut self, kind: &'static str, class: &str, name: &str, sub: &str, kids: Vec<Node>) -> i64 {
		self.next += 1;
		*self.count.entry(kind).or_default() += 1;
		self.objects.push(Node { name: kind.into(), props: vec![self.next.into(), format!("{name}\0\x01{class}").into(), sub.into()], kids });
		self.next
	}
	fn link(&mut self, a: i64, b: i64) {
		self.links.push(Node::of("C", "OO").with(a).with(b));
	}
	fn link_to(&mut self, a: i64, b: i64, prop: &str) {
		self.links.push(Node::of("C", "OP").with(a).with(b).with(prop));
	}
}

pub fn write(doc: &Document, path: &Path, set: &Settings) -> Result<Report> {
	let Package { json, bin, mut report, bodies, objects, space } = pack(doc, set)?;
	let g = Glb { json, bin, dir: Default::default() };
	let nodes = g.json["nodes"].as_array().context("the scene is empty")?.clone();
	let fps = doc.active_scene().fps;
	let mut o = Out { next: 1_000_000, objects: vec![], links: vec![], count: Default::default() };
	let trs = |n: &serde_json::Value| -> (Vec3, Quat, Vec3) {
		let v = |k: &str| n[k].as_array().map(|a| a.iter().filter_map(|v| v.as_f64()).map(|v| v as f32).collect::<Vec<_>>());
		(v("translation").map_or(Vec3::ZERO, |v| Vec3::from_slice(&v)), v("rotation").map_or(Quat::IDENTITY, |v| Quat::from_slice(&v)), v("scale").map_or(Vec3::ONE, |v| Vec3::from_slice(&v)))
	};
	let n = nodes.len();
	let mut parent = vec![None; n];
	for (i, k) in nodes.iter().enumerate() {
		k["children"].as_array().into_iter().flatten().filter_map(|c| c.as_u64()).for_each(|c| parent[c as usize] = Some(i));
	}
	// ---- lights look along -Y here and cameras along X
	let turn = |i: usize| -> Quat {
		let Some(d) = objects[i].and_then(|o| doc.objects.get(o)).and_then(|o| o.data) else { return Quat::IDENTITY };
		if d.id::<Light>().is_some() { Quat::from_rotation_x(std::f32::consts::FRAC_PI_2) } else if d.id::<Camera>().is_some() { Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) } else { Quat::IDENTITY }
	};
	let fix: Vec<Quat> = (0..n).map(turn).collect();
	// a place in the tree: turned back out of the parent's extra turn, and into our own
	let place = |i: usize, (t, q, s): (Vec3, Quat, Vec3)| -> (Vec3, Quat, Vec3) {
		let up = parent[i].map_or(Quat::IDENTITY, |p| fix[p].inverse());
		(up * t * METRE, up * q * fix[i], if fix[i] == Quat::IDENTITY { s } else { (Mat4::from_quat(fix[i].inverse()) * Mat4::from_scale(s) * Mat4::from_quat(fix[i])).to_scale_rotation_translation().0 })
	};
	let skins = g.json["skins"].as_array().cloned().unwrap_or_default();
	let mut bone = vec![false; n];
	skins.iter().flat_map(|s| s["joints"].as_array().into_iter().flatten()).filter_map(|j| j.as_u64()).for_each(|j| bone[j as usize] = true);
	for i in 0..n {
		// bones that move no mesh are bones too
		bone[i] |= objects[i].is_none() && nodes[i].get("mesh").is_none();
	}
	let mut world = vec![Mat4::IDENTITY; n];
	let mut order: Vec<usize> = (0..n).collect();
	order.sort_by_key(|i| std::iter::successors(parent[*i], |p| parent[*p]).count());
	for i in &order {
		let (t, q, s) = place(*i, trs(&nodes[*i]));
		world[*i] = parent[*i].map_or(Mat4::IDENTITY, |p| world[p]) * Mat4::from_scale_rotation_translation(s, q, t);
	}

	// ---- surfaces
	let mut mats: FxHashMap<Id<Material>, i64> = FxHashMap::default();
	let mut files: FxHashMap<String, i64> = FxHashMap::default();
	// ---- the tree
	let mut ids = vec![0i64; n];
	let mut still = vec![([0.0; 3], [0.0; 3], [1.0; 3]); n];
	for i in 0..n {
		let x = objects[i].and_then(|o| doc.objects.get(o));
		let (t, q, s) = place(i, trs(&nodes[i]));
		let r = near(angles(q.normalize()), [0.0; 3]);
		still[i] = (d3(t), r, d3(s));
		let mut l = vec![pick("RotationOrder", 0), yes("RotationActive", true), pick("InheritType", 1), three("Lcl Translation", "Lcl Translation", "", d3(t)), three("Lcl Rotation", "Lcl Rotation", "", r), three("Lcl Scaling", "Lcl Scaling", "", d3(s)), p("Visibility", "Visibility", "", "A", [1.0f64.into()])];
		for (k, v) in nodes[i]["extras"].as_object().into_iter().flatten() {
			l.push(match v {
				serde_json::Value::Number(v) => p(k, "double", "Number", "AU", [v.as_f64().unwrap_or(0.0).into()]),
				serde_json::Value::Bool(b) => p(k, "bool", "", "AU", [(*b as i32).into()]),
				v => p(k, "KString", "", "U", [v.as_str().map_or_else(|| v.to_string(), String::from).into()]),
			});
		}
		let data = x.and_then(|x| x.data);
		let light = data.and_then(|d| d.id::<Light>()).and_then(|l| doc.lights.get(l));
		let camera = data.and_then(|d| d.id::<Camera>()).and_then(|c| doc.cameras.get(c));
		let kind = if nodes[i].get("mesh").is_some() { "Mesh" } else if bone[i] { "LimbNode" } else if light.is_some() { "Light" } else if camera.is_some() { "Camera" } else { "Null" };
		let name = nodes[i]["name"].as_str().unwrap_or("Object").to_string();
		ids[i] = o.object("Model", "Model", &name, kind, vec![Node::of("Version", 232), block(l), Node::of("Shading", true), Node::of("Culling", "CullingOff")]);
		let id = ids[i];
		let attribute = match kind {
			"LimbNode" => {
				let l = (0..n).filter(|k| parent[*k] == Some(i) && bone[*k]).map(|k| Vec3::from_array(trs(&nodes[k]).0.to_array()).length() * METRE).fold(0.0f32, f32::max);
				Some(("LimbNode", vec![block(vec![num("Size", if l > 0.0 { l as f64 } else { 10.0 })]), Node::of("TypeFlags", "Skeleton")]))
			}
			"Null" => Some(("Null", vec![block(vec![num("Size", METRE as f64)]), Node::of("TypeFlags", "Null")])),
			"Light" => light.map(|l| ("Light", lamp(l))),
			"Camera" => camera.map(|c| ("Camera", lens(c, doc, space.scale))),
			_ => None,
		};
		if let Some((sub, kids)) = attribute {
			let a = o.object("NodeAttribute", "NodeAttribute", &name, sub, kids);
			o.link(a, id);
		}
	}
	for i in 0..n {
		o.link(ids[i], parent[i].map_or(0, |p| ids[p]));
	}
	// ---- meshes
	let mut made: FxHashMap<usize, (i64, Vec<i64>)> = FxHashMap::default();
	for i in 0..n {
		let Some(m) = nodes[i]["mesh"].as_u64().map(|m| m as usize) else { continue };
		let b = &bodies[m];
		if let Entry::Vacant(e) = made.entry(m) {
			let name = g.json["meshes"][m]["name"].as_str().unwrap_or("Mesh");
			let id = o.object("Geometry", "Geometry", name, "Mesh", shape(&b.mesh, &b.normals, &|v| space.to_file(v) * METRE, &|v| space.back(v)));
			// ---- shape keys
			let mut channels = Vec::new();
			if !b.keys.is_empty() {
				let d = o.object("Deformer", "Deformer", name, "BlendShape", vec![Node::of("Version", 101)]);
				o.link(d, id);
				for (key, v, move_) in &b.keys {
					let at: Vec<i32> = (0..move_.len()).filter(|k| move_[*k].length() > 1e-9).map(|k| k as i32).collect();
					let v3: Vec<f64> = at.iter().flat_map(|k| d3(space.to_file(move_[*k as usize]) * METRE)).collect();
					let nothing = vec![0.0f64; v3.len()];
					let c = o.object("Deformer", "SubDeformer", key, "BlendShapeChannel", vec![Node::of("Version", 100), Node::of("DeformPercent", *v as f64 * 100.0), Node::of("FullWeights", vec![100.0f64]), block(vec![value("DeformPercent", *v as f64 * 100.0)])]);
					o.link(c, d);
					let s = o.object("Geometry", "Geometry", key, "Shape", vec![Node::of("Version", 100), Node::of("Indexes", at), Node::of("Vertices", v3), Node::of("Normals", nothing)]);
					o.link(s, c);
					channels.push(c);
				}
			}
			e.insert((id, channels));
		}
		let geo = made[&m].0;
		o.link(geo, ids[i]);
		let slots = b.mesh.ints(attr::MATERIAL).map_or(1, |s| s.iter().max().copied().unwrap_or(0).max(0) as usize + 1).max(b.materials.len());
		for k in 0..slots {
			// every slot needs its material, or the numbers of the faces shift
			let id = b.materials.get(k).copied().flatten().unwrap_or(Id::NONE);
			if id == Id::NONE && b.materials.iter().all(|m| m.is_none()) {
				break;
			}
			let mat = match mats.get(&id) {
				Some(m) => *m,
				None => {
					let l = look_of(doc, id);
					let made = surface(&mut o, doc, &l, &mut files, set, &mut report)?;
					mats.insert(id, made);
					made
				}
			};
			o.link(mat, ids[i]);
		}
		// ---- the skeleton that moves it
		if let Some(s) = nodes[i]["skin"].as_u64().map(|s| &skins[s as usize]) {
			let joints: Vec<usize> = s["joints"].as_array().into_iter().flatten().filter_map(|j| j.as_u64()).map(|j| j as usize).collect();
			let (bind, _) = g.floats(s["inverseBindMatrices"].as_u64().context("a skin without its bind")? as usize)?;
			let d = o.object("Deformer", "Deformer", nodes[i]["name"].as_str().unwrap_or("Skin"), "Skin", vec![Node::of("Version", 101), Node::of("Link_DeformAcuracy", 50.0f64), Node::of("SkinningType", "Linear")]);
			o.link(d, geo);
			let metre = Mat4::from_scale(Vec3::splat(METRE));
			for (k, j) in joints.iter().enumerate() {
				let from = metre * Mat4::from_cols_slice(&bind[k * 16..k * 16 + 16]) * metre.inverse();
				let (mut at, mut w): (Vec<i32>, Vec<f64>) = Default::default();
				match b.joints.iter().find(|x| x.1 as usize == k).and_then(|x| b.mesh.group(&x.0)) {
					Some(g) => g.iter().enumerate().filter(|x| *x.1 > 1e-5).for_each(|(v, x)| {
						at.push(v as i32);
						w.push(*x as f64);
					}),
					None => {
						// what no bone holds
						let l: Vec<_> = b.joints.iter().filter_map(|x| b.mesh.group(&x.0)).collect();
						(0..b.mesh.verts()).filter(|v| l.iter().all(|g| g[*v] <= 1e-5)).for_each(|v| {
							at.push(v as i32);
							w.push(1.0);
						});
					}
				}
				let mut kids = vec![Node::of("Version", 100), Node::of("UserData", "").with("")];
				if !at.is_empty() {
					kids.extend([Node::of("Indexes", at), Node::of("Weights", w)]);
				}
				kids.extend([Node::of("Transform", mat(from)), Node::of("TransformLink", mat(world[i] * from.inverse()))]);
				let c = o.object("Deformer", "SubDeformer", nodes[*j]["name"].as_str().unwrap_or("Bone"), "Cluster", kids);
				o.link(c, d);
				o.link(ids[*j], c);
			}
			let mut pose = vec![Node::of("Type", "BindPose"), Node::of("Version", 100), Node::of("NbPoseNodes", joints.len() as i32 + 1)];
			let mut stand = |id: i64, m: Mat4| pose.push(Node { name: "PoseNode".into(), props: vec![], kids: vec![Node::of("Node", id), Node::of("Matrix", mat(m))] });
			stand(ids[i], world[i]);
			for (k, j) in joints.iter().enumerate() {
				let from = metre * Mat4::from_cols_slice(&bind[k * 16..k * 16 + 16]) * metre.inverse();
				stand(ids[*j], world[i] * from.inverse());
			}
			o.object("Pose", "Pose", nodes[i]["name"].as_str().unwrap_or("Pose"), "BindPose", pose);
		}
	}
	// ---- movement: a key on every frame, because turns are angles here
	let mut last = 0i64;
	let mut first_clip = String::new();
	for a in g.json["animations"].as_array().into_iter().flatten() {
		let name = a["name"].as_str().unwrap_or("Animation");
		let mut end = 0.0f32;
		let mut rows: Vec<(usize, &str, Vec<f32>, Vec<f32>)> = Vec::new();
		for c in a["channels"].as_array().into_iter().flatten() {
			let (Some(node), Some(s)) = (c["target"]["node"].as_u64(), c["sampler"].as_u64()) else { continue };
			let s = &a["samplers"][s as usize];
			let get = |k: &str| s[k].as_u64().and_then(|i| g.floats(i as usize).ok()).map(|f| f.0).unwrap_or_default();
			let (t, v) = (get("input"), get("output"));
			end = end.max(t.last().copied().unwrap_or(0.0));
			rows.push((node as usize, c["target"]["path"].as_str().unwrap_or(""), t, v));
		}
		if rows.is_empty() {
			continue;
		}
		let frames = (end as f64 * fps).round() as usize + 1;
		let tick = |f: usize| (f as f64 / fps * TICKS).round() as i64;
		last = last.max(tick(frames - 1));
		if first_clip.is_empty() {
			first_clip = name.to_string();
		}
		let span = [time("LocalStop", tick(frames - 1)), time("ReferenceStop", tick(frames - 1))];
		let stack = o.object("AnimationStack", "AnimStack", name, "", vec![block(span.to_vec())]);
		let layer = o.object("AnimationLayer", "AnimLayer", "BaseLayer", "", vec![]);
		o.link(layer, stack);
		let curve = |o: &mut Out, node: i64, axis: &str, v: &[f64]| {
			// numbers that stand still need one key
			let same = v.iter().all(|x| (x - v[0]).abs() < 1e-9);
			let k = if same { 1 } else { v.len() };
			let c = o.object("AnimationCurve", "AnimCurve", "", "", vec![
				Node::of("Default", v[0]),
				Node::of("KeyVer", 4008),
				Node::of("KeyTime", (0..k).map(tick).collect::<Vec<i64>>()),
				Node::of("KeyValueFloat", v[..k].iter().map(|v| *v as f32).collect::<Vec<f32>>()),
				Node::of("KeyAttrFlags", vec![0x04i32]),
				Node::of("KeyAttrDataFloat", vec![0.0f32; 4]),
				Node::of("KeyAttrRefCount", vec![k as i32]),
			]);
			o.link_to(c, node, axis);
		};
		// value at a frame between the keys
		let at = |t: &[f32], f: usize| -> (usize, usize, f32) {
			let s = (f as f64 / fps) as f32;
			let k = t.partition_point(|x| *x <= s + 1e-5);
			if k == 0 {
				return (0, 0, 0.0);
			}
			let k = k - 1;
			if k + 1 >= t.len() { (k, k, 0.0) } else { (k, k + 1, ((s - t[k]) / (t[k + 1] - t[k]).max(1e-9)).clamp(0.0, 1.0)) }
		};
		let mut movers: Vec<usize> = rows.iter().filter(|r| r.1 != "weights").map(|r| r.0).collect();
		movers.sort_unstable();
		movers.dedup();
		for i in movers {
			let base = trs(&nodes[i]);
			let row = |k: &str| rows.iter().find(|r| r.0 == i && r.1 == k);
			let v3 = |k: &str, or: Vec3, f: usize| row(k).map_or(or, |r| { let (a, b, x) = at(&r.2, f); Vec3::from_slice(&r.3[a * 3..]).lerp(Vec3::from_slice(&r.3[b * 3..]), x) });
			let q = |f: usize| row("rotation").map_or(base.1, |r| { let (a, b, x) = at(&r.2, f); Quat::from_slice(&r.3[a * 4..]).slerp(Quat::from_slice(&r.3[b * 4..]), x) });
			let mut all: Vec<([f64; 3], [f64; 3], [f64; 3])> = Vec::with_capacity(frames);
			for f in 0..frames {
				let (t, r, s) = place(i, (v3("translation", base.0, f), q(f), v3("scale", base.2, f)));
				let before = all.last().map_or(still[i].1, |x| x.1);
				all.push((d3(t), near(angles(r.normalize()), before), d3(s)));
			}
			for (k, prop, used) in [("T", "Lcl Translation", row("translation").is_some()), ("R", "Lcl Rotation", row("rotation").is_some()), ("S", "Lcl Scaling", row("scale").is_some())] {
				if !used {
					continue;
				}
				let get = |f: usize, a: usize| match k { "T" => all[f].0[a], "R" => all[f].1[a], _ => all[f].2[a] };
				let c = o.object("AnimationCurveNode", "AnimCurveNode", k, "", vec![block(["d|X", "d|Y", "d|Z"].iter().enumerate().map(|(a, n)| value(n, get(0, a))).collect())]);
				o.link(c, layer);
				o.link_to(c, ids[i], prop);
				for (a, n) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
					curve(&mut o, c, n, &(0..frames).map(|f| get(f, a)).collect::<Vec<_>>());
				}
			}
		}
		for (i, _, t, v) in rows.iter().filter(|r| r.1 == "weights") {
			let Some(ch) = nodes[*i]["mesh"].as_u64().and_then(|m| made.get(&(m as usize))).map(|m| m.1.clone()).filter(|c| !c.is_empty()) else { continue };
			for (k, id) in ch.iter().enumerate() {
				let l: Vec<f64> = (0..frames).map(|f| { let (a, b, x) = at(t, f); let g = |r: usize| v[r * ch.len() + k]; ((g(a) + (g(b) - g(a)) * x) * 100.0) as f64 }).collect();
				let c = o.object("AnimationCurveNode", "AnimCurveNode", "DeformPercent", "", vec![block(vec![value("d|DeformPercent", l[0])])]);
				o.link(c, layer);
				o.link_to(c, *id, "DeformPercent");
				curve(&mut o, c, "d|DeformPercent", &l);
			}
		}
	}

	// ---- the file
	let mut root = Node::default();
	let made_by = format!("{} {}", r3d_core::APP_NAME, r3d_core::VERSION);
	let stamp = Node { name: "CreationTimeStamp".into(), props: vec![], kids: [("Version", 1000), ("Year", 1970), ("Month", 1), ("Day", 1), ("Hour", 10), ("Minute", 0), ("Second", 0), ("Millisecond", 0)].map(|(k, v)| Node::of(k, v)).to_vec() };
	root.put(Node { name: "FBXHeaderExtension".into(), props: vec![], kids: vec![Node::of("FBXHeaderVersion", 1003), Node::of("FBXVersion", 7400), Node::of("EncryptionType", 0), stamp, Node::of("Creator", made_by.as_str())] });
	root.put(Node::of("FileId", vec![0x28u8, 0xb3, 0x2a, 0xeb, 0xb6, 0x24, 0xcc, 0xc2, 0xbf, 0xc8, 0xb0, 0x2a, 0xa9, 0x2b, 0xfc, 0xf1]));
	root.put(Node::of("CreationTime", "1970-01-01 10:00:00:000")).put(Node::of("Creator", made_by.as_str()));
	let mode = [(24.0, 11), (25.0, 10), (30.0, 6), (50.0, 4), (60.0, 3), (48.0, 5), (100.0, 2), (120.0, 1), (72.0, 16), (96.0, 15)].iter().find(|m| (m.0 - fps).abs() < 1e-6).map_or(14, |m| m.1);
	root.put(Node { name: "GlobalSettings".into(), props: vec![], kids: vec![Node::of("Version", 1000), block(vec![int("UpAxis", 1), int("UpAxisSign", 1), int("FrontAxis", 2), int("FrontAxisSign", 1), int("CoordAxis", 0), int("CoordAxisSign", 1), int("OriginalUpAxis", 2), int("OriginalUpAxisSign", 1), num("UnitScaleFactor", 100.0 / METRE as f64), num("OriginalUnitScaleFactor", 100.0 / METRE as f64), p("AmbientColor", "ColorRGB", "Color", "", [0.0.into(), 0.0.into(), 0.0.into()]), p("DefaultCamera", "KString", "", "", ["Producer Perspective".into()]), pick("TimeMode", mode), time("TimeSpanStart", 0), time("TimeSpanStop", last.max(TICKS as i64)), num("CustomFrameRate", if mode == 14 { fps } else { -1.0 })])] });
	root.put(Node { name: "Documents".into(), props: vec![], kids: vec![Node::of("Count", 1), Node { name: "Document".into(), props: vec![999_999i64.into(), "Scene".into(), "Scene".into()], kids: vec![block(vec![p("SourceObject", "object", "", "", []), p("ActiveAnimStackName", "KString", "", "", [first_clip.as_str().into()])]), Node::of("RootNode", 0i64)] }] });
	root.put(Node::new("References"));
	let mut kinds = vec![Node::of("Version", 100), Node::of("Count", o.count.values().sum::<i32>() + 1), Node { name: "ObjectType".into(), props: vec!["GlobalSettings".into()], kids: vec![Node::of("Count", 1)] }];
	for (k, v) in &o.count {
		kinds.push(Node { name: "ObjectType".into(), props: vec![(*k).into()], kids: vec![Node::of("Count", *v)] });
	}
	root.put(Node { name: "Definitions".into(), props: vec![], kids: kinds });
	root.put(Node { name: "Objects".into(), props: vec![], kids: o.objects });
	root.put(Node { name: "Connections".into(), props: vec![], kids: o.links });
	root.put(Node { name: "Takes".into(), props: vec![], kids: vec![Node::of("Current", first_clip.as_str())] });
	crate::common::write(path, &super::file::write(&root, 7400)?)?;
	Ok(report)
}

fn lamp(l: &Light) -> Vec<Node> {
	let kind = match l.kind { LightKind::Sun => 1, LightKind::Spot => 2, LightKind::Area => 3, _ => 0 };
	let outer = l.spot_size.to_degrees() as f64;
	vec![Node::of("GeometryVersion", 124), block(vec![pick("LightType", kind), yes("CastLight", true), color("Color", l.color), value("Intensity", (l.power * l.exposure.exp2()) as f64 * 100.0), value("OuterAngle", outer), value("InnerAngle", outer * (1.0 - l.spot_blend as f64)), pick("DecayType", if l.kind == LightKind::Sun { 0 } else { 2 }), yes("CastShadows", l.cast_shadow)]), Node::of("TypeFlags", "Light")]
}
fn lens(c: &Camera, doc: &Document, unit: f32) -> Vec<Node> {
	let r = &doc.active_scene().render;
	let a = r.width as f64 / r.height.max(1) as f64;
	let (w, h) = (c.sensor_width as f64 / 25.4, c.sensor_width as f64 / 25.4 / a);
	let flat = c.kind == CameraKind::Orthographic;
	let deg = |s: f64| (s * 25.4 * 0.5 / c.lens.max(1e-3) as f64).atan().to_degrees() * 2.0;
	vec![block(vec![
		pick("CameraProjectionType", flat as i32), pick("AspectRatioMode", 2), num("AspectWidth", r.width as f64), num("AspectHeight", r.height as f64), num("FilmWidth", w), num("FilmHeight", h), num("FilmAspectRatio", a), pick("ApertureMode", 3), pick("GateFit", 2),
		value("FocalLength", c.lens as f64), p("FieldOfView", "FieldOfView", "", "A", [deg(w).into()]), p("FieldOfViewX", "FieldOfViewX", "", "A", [deg(w).into()]), p("FieldOfViewY", "FieldOfViewY", "", "A", [deg(h).into()]), value("FilmOffsetX", c.shift.x as f64 * w), value("FilmOffsetY", c.shift.y as f64 * w), value("OrthoZoom", if flat { c.ortho_scale as f64 } else { 1.0 }),
		num("NearPlane", (c.clip_start / unit * METRE) as f64), num("FarPlane", (c.clip_end / unit * METRE) as f64),
	]), Node::of("TypeFlags", "Camera"), Node::of("GeometryVersion", 124)]
}

fn surface(o: &mut Out, doc: &Document, l: &Look, files: &mut FxHashMap<String, i64>, set: &Settings, report: &mut Report) -> Result<i64> {
	let shine = ((1.0 - l.roughness.clamp(0.0, 1.0)) * 10.0).powi(2) as f64;
	let clear = 1.0 - l.base.w.clamp(0.0, 1.0) as f64;
	let props = vec![
		p("ShadingModel", "KString", "", "", ["phong".into()]), yes("MultiLayer", false),
		color("EmissiveColor", l.emission), value("EmissiveFactor", l.emission_strength as f64), color("AmbientColor", Vec3::ZERO), value("AmbientFactor", 0.0),
		color("DiffuseColor", l.base.truncate()), value("DiffuseFactor", 1.0), color("TransparentColor", Vec3::ONE), value("TransparencyFactor", clear), value("Opacity", 1.0 - clear),
		color("SpecularColor", Vec3::ONE), value("SpecularFactor", l.specular as f64 * 0.5), value("Shininess", shine), value("ShininessExponent", shine), color("ReflectionColor", Vec3::ONE), value("ReflectionFactor", l.metallic as f64),
		three("NormalMap", "Vector3D", "Vector", [0.0; 3]), num("BumpFactor", l.normal_strength as f64),
	];
	let m = o.object("Material", "Material", &l.name, "", vec![Node::of("Version", 102), Node::of("ShadingModel", "phong"), Node::of("MultiLayer", 0), block(props)]);
	for x in &l.maps {
		let to = match x.input { "Base Color" => "DiffuseColor", "Normal" => "NormalMap", "Emission Color" => "EmissiveColor", "Metallic" => "ReflectionFactor", "Roughness" => "ShininessExponent", "Alpha" => "TransparencyFactor", _ => continue };
		let Some(i) = doc.images.get(x.image) else { continue };
		let key = format!("{}|{}", x.image.idx, x.channel);
		let video = match files.get(&key) {
			Some(v) => *v,
			None => {
				let (mut w, mut h, mut rgba) = match pixels(i) {
					Ok(p) => p,
					Err(e) => {
						report.notes.push(format!("{e:#}"));
						continue;
					}
				};
				if set.max_picture > 0 && w.max(h) > set.max_picture {
					let k = set.max_picture as f32 / w.max(h) as f32;
					let b = image::RgbaImage::from_raw(w, h, rgba).context("a picture with the wrong size")?;
					let b = image::imageops::resize(&b, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), image::imageops::FilterType::CatmullRom);
					(w, h, rgba) = (b.width(), b.height(), b.into_raw());
				}
				// one channel of a packed picture becomes a grey one
				let c = match x.channel { "r" => Some(0), "g" => Some(1), "b" => Some(2), "a" if to != "TransparencyFactor" => Some(3), _ => None };
				if let Some(c) = c {
					rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| *p.first_chunk_mut::<3>().unwrap() = [p[c]; 3]);
					rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
				}
				let stem = i.name.rsplit_once('.').map_or(i.name.as_str(), |s| s.0);
				let name = if c.is_some() { format!("{stem}_{}.png", x.input) } else { format!("{stem}.png") };
				let v = o.object("Video", "Video", &name, "Clip", vec![Node::of("Type", "Clip"), block(vec![p("Path", "KString", "XRefUrl", "", [name.as_str().into()])]), Node::of("UseMipMap", 0), Node::of("Filename", name.as_str()), Node::of("RelativeFilename", name.as_str()), Node::of("Content", png(w, h, &rgba)?)]);
				files.insert(key, v);
				v
			}
		};
		let name = i.name.clone();
		let two = |n: &str, a: f32, b: f32, c: f64| three(n, "Vector3D", "Vector", [a as f64, b as f64, c]);
		let t = o.object("Texture", "Texture", &name, "", vec![
			Node::of("Type", "TextureVideoClip"), Node::of("Version", 202), Node::of("TextureName", format!("{name}\0\x01Texture")), Node::of("Media", format!("{name}\0\x01Video")), Node::of("FileName", name.as_str()), Node::of("RelativeFilename", name.as_str()),
			block(vec![pick("TextureTypeUse", 0), pick("AlphaSource", if x.input == "Alpha" { 1 } else { 0 }), yes("UseMaterial", true), pick("WrapModeU", (x.extension == "extend") as i32), pick("WrapModeV", (x.extension == "extend") as i32), p("UVSet", "KString", "", "", [x.uv.as_str().into()]), two("Translation", x.offset.x, x.offset.y, 0.0), three("Rotation", "Vector3D", "Vector", [0.0, 0.0, x.rotation.to_degrees() as f64]), two("Scaling", x.scale.x, x.scale.y, 1.0)]),
		]);
		o.link(video, t);
		o.link_to(t, m, to);
	}
	Ok(m)
}

fn shape(m: &Mesh, normals: &[Vec3], place: &dyn Fn(Vec3) -> Vec3, turn: &dyn Fn(Vec3) -> Vec3) -> Vec<Node> {
	let element = |name: &str, label: &str, map: &str, how: &str| Node { name: name.into(), props: vec![0i32.into()], kids: vec![Node::of("Version", if name == "LayerElementNormal" || name == "LayerElementSmoothing" { 102 } else { 101 }), Node::of("Name", label), Node::of("MappingInformationType", map), Node::of("ReferenceInformationType", how)] };
	let mut index: Vec<i32> = Vec::with_capacity(m.corners());
	let mut first: FxHashMap<[u32; 2], i32> = FxHashMap::default();
	for f in 0..m.faces() {
		let v = m.face_verts(f);
		for k in 0..v.len() {
			let (a, b) = (v[k], v[(k + 1) % v.len()]);
			first.entry([a.min(b), a.max(b)]).or_insert(index.len() as i32);
			index.push(if k + 1 == v.len() { !(v[k] as i32) } else { v[k] as i32 });
		}
	}
	let mut out = vec![block(vec![]), Node::of("GeometryVersion", 124), Node::of("Vertices", m.positions.iter().flat_map(|p| d3(place(*p))).collect::<Vec<f64>>()), Node::of("PolygonVertexIndex", index)];
	// edges that belong to a face, by the corner they start from
	let edges: Vec<(usize, i32)> = m.edges.iter().enumerate().filter_map(|(i, e)| Some((i, *first.get(&[e[0].min(e[1]), e[0].max(e[1])])?))).collect();
	out.push(Node::of("Edges", edges.iter().map(|e| e.1).collect::<Vec<i32>>()));
	let mut layers: Vec<(&str, i32)> = Vec::new();
	let mut n = element("LayerElementNormal", "", "ByPolygonVertex", "Direct");
	n.put(Node::of("Normals", normals.iter().flat_map(|n| d3(turn(*n))).collect::<Vec<f64>>()));
	out.push(n);
	layers.push(("LayerElementNormal", 0));
	let sharp = m.bools(attr::SHARP_EDGE);
	let mut s = element("LayerElementSmoothing", "", "ByEdge", "Direct");
	s.put(Node::of("Smoothing", edges.iter().map(|e| sharp.is_none_or(|s| s[e.0] == 0) as i32).collect::<Vec<i32>>()));
	out.push(s);
	layers.push(("LayerElementSmoothing", 0));
	if let Some(c) = m.floats(attr::CREASE).filter(|c| c.iter().any(|v| *v > 0.0)) {
		let mut n = element("LayerElementEdgeCrease", "", "ByEdge", "Direct");
		n.put(Node::of("EdgeCrease", edges.iter().map(|e| c[e.0] as f64).collect::<Vec<f64>>()));
		out.push(n);
		layers.push(("LayerElementEdgeCrease", 0));
	}
	let mut names = m.uv_names();
	if let Some(k) = names.iter().position(|n| *n == m.active_uv) {
		names[..=k].rotate_right(1);
	}
	let mut more: Vec<(i32, i32)> = Vec::new();
	for (k, name) in names.iter().enumerate() {
		let Some(u) = m.vec2s(name).filter(|u| u.len() == m.corners()) else { continue };
		let mut seen: FxHashMap<[u32; 2], i32> = FxHashMap::default();
		let mut all: Vec<f64> = Vec::new();
		let ind: Vec<i32> = u.iter().map(|v| *seen.entry((*v + 0.0).to_array().map(f32::to_bits)).or_insert_with(|| {
			all.extend([v.x as f64, v.y as f64]);
			all.len() as i32 / 2 - 1
		})).collect();
		let mut n = element("LayerElementUV", name, "ByPolygonVertex", "IndexToDirect");
		n.props[0] = (k as i32).into();
		n.put(Node::of("UV", all)).put(Node::of("UVIndex", ind));
		out.push(n);
		if k == 0 { layers.push(("LayerElementUV", 0)) } else { more.push((k as i32, k as i32)) }
	}
	let c = if m.active_color.is_empty() { attr::COLOR } else { &m.active_color };
	if let Some(a) = m.attrs.get(c).filter(|a| matches!(a.domain, r3d_core::Domain::Corner | r3d_core::Domain::Vertex)) {
		let v: Vec<f64> = (0..m.corners()).flat_map(|k| a.data.get4(if a.domain == r3d_core::Domain::Corner { k } else { m.corner_verts[k] as usize }).to_array()).map(|v| v as f64).collect();
		let mut n = element("LayerElementColor", c, "ByPolygonVertex", "IndexToDirect");
		n.put(Node::of("Colors", v)).put(Node::of("ColorIndex", (0..m.corners() as i32).collect::<Vec<i32>>()));
		out.push(n);
		layers.push(("LayerElementColor", 0));
	}
	let mut n = match m.ints(attr::MATERIAL) {
		Some(s) => {
			let mut n = element("LayerElementMaterial", "", "ByPolygon", "IndexToDirect");
			n.put(Node::of("Materials", s.iter().map(|s| (*s).max(0)).collect::<Vec<i32>>()));
			n
		}
		None => {
			let mut n = element("LayerElementMaterial", "", "AllSame", "IndexToDirect");
			n.put(Node::of("Materials", vec![0i32]));
			n
		}
	};
	n.props[0] = 0i32.into();
	out.push(n);
	layers.push(("LayerElementMaterial", 0));
	let entry = |k: &str, i: i32| Node { name: "LayerElement".into(), props: vec![], kids: vec![Node::of("Type", k), Node::of("TypedIndex", i)] };
	let mut l = Node::of("Layer", 0);
	l.put(Node::of("Version", 100));
	layers.iter().for_each(|(k, i)| {
		l.put(entry(k, *i));
	});
	out.push(l);
	for (k, i) in more {
		let mut l = Node::of("Layer", k);
		l.put(Node::of("Version", 100)).put(entry("LayerElementUV", i));
		out.push(l);
	}
	out
}
