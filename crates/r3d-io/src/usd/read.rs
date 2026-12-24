//! A stage becomes ordinary objects.
use super::stage::{self, Files};
use super::{Layer, Prim, Prop, Spec, V, shape};
use crate::common::{Look, Map, Space, material};
use crate::gltf_in::{Given, Ready, Settings, read_placed, uv_name};
use crate::gltf_out::thin;
use anyhow::{Context, Result, ensure};
use glam::{DMat4, DQuat, DVec3, Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::{AreaShape, AttrData, Camera, CameraKind, ColorSpace, Curve, CurveHandle, CurvePoint, DataRef, Document, Domain, FCurve, Id, Image, Interp, Keyframe, Light, LightKind, Material, Mesh, Object, ShapeKey, Spline, SplineKind, World, WorldKind, attr};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};
use std::path::Path;
use std::sync::Arc;

type Parts = ([f32; 3], [f32; 4], [f32; 3]);
/// What children take over from above.
#[derive(Clone, Default)]
struct Ctx {
	material: Option<String>,
	skeleton: Option<String>,
	hidden: bool,
	depth: usize,
}
struct Skeleton {
	/// nodes of the joints
	nodes: Vec<usize>,
	bind: Vec<DMat4>,
	name: String,
	used: bool,
}
/// A skinned mesh that waits for its skeleton: node, path of the skeleton, joints it uses, place in the space of the skeleton.
struct Bound {
	node: usize,
	skeleton: String,
	place: DMat4,
}
struct In<'a> {
	doc: &'a mut Document,
	stage: &'a Layer,
	files: &'a mut Files,
	notes: Vec<String>,
	out: Given,
	nodes: Vec<Json>,
	roots: Vec<usize>,
	samplers: Vec<Json>,
	channels: Vec<Json>,
	mats: FxHashMap<String, Id<Material>>,
	pictures: FxHashMap<(String, bool), Option<Id<Image>>>,
	meshes: FxHashMap<(usize, usize, String), usize>,
	skeletons: FxHashMap<String, Skeleton>,
	bound: Vec<Bound>,
	sp: Space,
	/// frames per time code, and the first frame of the scene
	pace: f64,
	fps: f64,
	start: f64,
	/// movement of cameras and lights: whose, path, frames and values
	later: Vec<(DataRef, &'static str, Vec<(f64, f64)>)>,
	/// nodes that come and go: frame, hidden
	blink: Vec<(usize, Vec<(f64, bool)>)>,
	/// written by the program of the .blend files, which counts light in its own way
	kin: bool,
	animation: bool,
	/// what a wrapper round everything does to the things in it
	base: DMat4,
	/// the wrapper only turns, and that is done by reading with Z up
	undone: bool,
	sky: bool,
}

/// The root that exporters, we among them, put round everything.
fn made(p: &Prim) -> bool {
	matches!(p.meta("customData"), Some(V::Dict(d)) if matches!(super::find(d, super::MAKER), Some(V::Dict(b)) if super::find(b, "generated").and_then(V::yes) == Some(true)))
}
pub fn read(doc: &mut Document, path: &Path, set: &Settings) -> Result<(Vec<Id<Object>>, Vec<String>)> {
	let s = stage::open(path)?;
	read_stage(doc, s, path, set)
}
/// The same for a layer that another format was told in.
pub fn read_layer(doc: &mut Document, l: Layer, notes: Vec<String>, path: &Path, set: &Settings) -> Result<(Vec<Id<Object>>, Vec<String>)> {
	read_stage(doc, stage::Stage::flat(l, notes), path, set)
}
fn read_stage(doc: &mut Document, mut s: stage::Stage, path: &Path, set: &Settings) -> Result<(Vec<Id<Object>>, Vec<String>)> {
	let l = std::mem::take(&mut s.layer);
	let num = |k: &str| l.get(k).and_then(V::num).filter(|v| *v > 0.0);
	let unit = num("metersPerUnit").unwrap_or(0.01);
	let mut y_up = l.get("upAxis").and_then(V::word) != Some("Z");
	// a wrapper that turns things with Z up: inside it nothing has to be turned
	let wrapped = |p: &Prim| made(p) && !moves(p) && local(p, f64::NAN).0.abs_diff_eq(DMat4::from_rotation_x(-std::f64::consts::FRAC_PI_2), 1e-6);
	let undone = y_up && !l.prims.is_empty() && l.prims.iter().all(wrapped);
	y_up &= !undone;
	let rate = num("timeCodesPerSecond").or(num("framesPerSecond")).unwrap_or(24.0);
	let fps = num("framesPerSecond").unwrap_or(rate);
	let empty = doc.objects.is_empty();
	let scale = set.scale * unit as f32 / (doc.active_scene().unit_scale as f32).max(1e-9);
	let kin = l.get("documentation").and_then(V::word).is_some_and(|d| d.strip_prefix(super::MAKER).is_some_and(|v| v.starts_with(" v")));
	let start = doc.active_scene().frame_start as f64;
	let mut i = In {
		doc, stage: &l, files: &mut s.files, notes: std::mem::take(&mut s.notes), out: Given::new(), nodes: vec![], roots: vec![], samplers: vec![], channels: vec![],
		mats: Default::default(), pictures: Default::default(), meshes: Default::default(), skeletons: Default::default(), bound: vec![],
		sp: Space { y_up, scale }, pace: fps / rate, fps, start, later: vec![], blink: vec![], kin, animation: set.animation, base: DMat4::IDENTITY, undone, sky: false,
	};
	(i.out.y_up, i.out.scale, i.out.fps) = (y_up, unit as f32, Some(fps));
	for p in &l.prims {
		i.walk(p, &format!("/{}", p.name), None, &Ctx::default(), false)?;
	}
	i.skins();
	let In { doc, mut out, nodes, roots, samplers, channels, mut notes, later, blink, pace, start, sky, .. } = i;
	if nodes.is_empty() {
		ensure!(sky, "the file has nothing that can be shown");
		return Ok((vec![], notes));
	}
	(out.json["nodes"], out.json["scenes"]) = (nodes.into(), json!([{ "nodes": roots }]));
	if !channels.is_empty() {
		let name = path.file_stem().map_or("Animation".to_string(), |s| s.to_string_lossy().into_owned());
		out.json["animations"] = json!([{ "name": name, "samplers": samplers, "channels": channels }]);
	}
	let (made, place) = read_placed(doc, out, set)?;
	if set.animation {
		let step = |v: f64, f: f64| Keyframe::with(f, v, Interp::Linear);
		for (r, p, l) in later {
			let c = FCurve { path: p.into(), keys: l.iter().map(|k| step(k.1, k.0)).collect::<Vec<_>>().into(), ..Default::default() };
			add_curves(doc, r, vec![c]);
		}
		for (n, l) in blink {
			let Some(o) = place.get(&n) else { continue };
			let c = ["hide_render", "hide_viewport"].map(|p| FCurve { path: p.into(), keys: l.iter().map(|k| Keyframe::with(k.0, k.1 as i32 as f64, Interp::Constant)).collect::<Vec<_>>().into(), ..Default::default() });
			add_curves(doc, (*o).into(), c.into());
		}
	}
	// an empty document takes over the length of the shot
	if empty {
		let s = doc.active_scene_mut();
		if let (Some(a), Some(b)) = (l.get("startTimeCode").and_then(V::num), l.get("endTimeCode").and_then(V::num)) {
			(s.frame_start, s.frame_end) = ((a * pace).round() as i32, ((b * pace).round() as i32).max((a * pace).round() as i32));
		}
		s.frame = s.frame_start as f64;
	}
	let _ = start;
	notes.dedup();
	Ok((made, notes))
}
fn add_curves(doc: &mut Document, r: DataRef, l: Vec<FCurve>) {
	let name = doc.name_of(r).unwrap_or("Action").to_string();
	let Some(a) = doc.anim(r).map(|a| a.action) else { return };
	if let Some(x) = doc.actions.get_mut(a) {
		x.curves.extend(l);
		return;
	}
	let a = doc.add(r3d_core::Action { name: format!("{name} Action"), curves: l, ..Default::default() });
	if let Some(x) = doc.anim_mut(r) {
		x.action = a;
	}
}

// ---- values in time
/// The value of an attribute at a time code. Numbers go straight from one sample to the next; words stay until the next.
fn at(p: &Prop, t: f64) -> Option<V> {
	if p.samples.is_empty() || !t.is_finite() {
		return p.value.clone().or_else(|| p.samples.first().map(|s| s.1.clone())).filter(|v| *v != V::None);
	}
	let k = p.samples.partition_point(|s| s.0 <= t + 1e-9);
	if k == 0 {
		return Some(p.samples[0].1.clone());
	}
	let (a, va) = &p.samples[k - 1];
	let Some((b, vb)) = p.samples.get(k) else { return Some(va.clone()) };
	let x = (t - a) / (b - a).max(1e-12);
	let mix = |a: f64, b: f64| a + (b - a) * x;
	Some(match (va, vb) {
		(V::Num(a), V::Num(b)) => V::Num(mix(*a, *b)),
		(V::Tuple(a), V::Tuple(b)) if a.len() == b.len() => {
			if p.ty.starts_with("quat") {
				let q = |v: &[f64]| DQuat::from_slice(v);
				V::Tuple(q(a).slerp(q(b), x).to_array().to_vec())
			} else {
				V::Tuple(a.iter().zip(b).map(|(a, b)| mix(*a, *b)).collect())
			}
		}
		(V::Floats(a, n), V::Floats(b, _)) if a.len() == b.len() && x > 1e-9 => {
			if p.ty.starts_with("quat") {
				V::Floats(Arc::new(a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).flat_map(|(a, b)| Quat::from_array(*a).slerp(Quat::from_array(*b), x as f32).to_array()).collect()), 4)
			} else {
				V::Floats(Arc::new(a.iter().zip(b.iter()).map(|(a, b)| a + (b - a) * x as f32).collect()), *n)
			}
		}
		_ => va.clone(),
	})
}
fn v3(v: &V) -> Option<DVec3> {
	v.tuple().filter(|t| t.len() == 3).map(DVec3::from_slice)
}
/// Where a prim stands in its parent, and whether it stands in the world instead.
fn local(p: &Prim, t: f64) -> (DMat4, bool) {
	let Some(V::Words(order)) = p.prop("xformOpOrder").and_then(|o| o.value.as_ref()) else { return (DMat4::IDENTITY, false) };
	let mut m = DMat4::IDENTITY;
	let mut free = false;
	for op in order.iter() {
		if op == "!resetXformStack!" {
			(m, free) = (DMat4::IDENTITY, true);
			continue;
		}
		let (name, back) = op.strip_prefix("!invert!").map_or((op.as_str(), false), |n| (n, true));
		let Some(v) = p.prop(name).and_then(|a| at(a, t)) else { continue };
		let kind = name.strip_prefix("xformOp:").unwrap_or(name).split(':').next().unwrap_or("");
		let turn = |a: char, d: f64| match a { 'X' => DQuat::from_rotation_x(d.to_radians()), 'Y' => DQuat::from_rotation_y(d.to_radians()), _ => DQuat::from_rotation_z(d.to_radians()) };
		let x = match kind {
			"translate" => v3(&v).map(DMat4::from_translation),
			"translateX" => v.num().map(|v| DMat4::from_translation(DVec3::X * v)),
			"translateY" => v.num().map(|v| DMat4::from_translation(DVec3::Y * v)),
			"translateZ" => v.num().map(|v| DMat4::from_translation(DVec3::Z * v)),
			"scale" => v3(&v).map(DMat4::from_scale),
			"scaleX" => v.num().map(|v| DMat4::from_scale(DVec3::new(v, 1.0, 1.0))),
			"scaleY" => v.num().map(|v| DMat4::from_scale(DVec3::new(1.0, v, 1.0))),
			"scaleZ" => v.num().map(|v| DMat4::from_scale(DVec3::new(1.0, 1.0, v))),
			"orient" => v.tuple().filter(|q| q.len() == 4).map(|q| DMat4::from_quat(DQuat::from_slice(q).normalize())),
			"transform" => v.tuple().filter(|m| m.len() == 16).map(DMat4::from_cols_slice),
			k => k.strip_prefix("rotate").and_then(|axes| match v3(&v) {
				// "rotateXYZ": first about X
				Some(r) if axes.len() == 3 => Some(DMat4::from_quat(axes.chars().fold(DQuat::IDENTITY, |q, a| turn(a, match a { 'X' => r.x, 'Y' => r.y, _ => r.z }) * q))),
				_ => v.num().filter(|_| axes.len() == 1).map(|d| DMat4::from_quat(turn(axes.chars().next().unwrap(), d))),
			}),
		};
		if let Some(x) = x.filter(|x| x.is_finite()) {
			m *= if back { x.inverse() } else { x };
		}
	}
	(m, free)
}
fn parts(m: DMat4) -> Parts {
	let (mut s, mut r, t) = m.to_scale_rotation_translation();
	if m.determinant() < 0.0 && s.x < 0.0 {
		// a mirror along all three axes says the same as one along x and half a turn
		let all = -DVec3::new(-s.x, s.y, s.z);
		(s, r) = (all, DQuat::from_mat3(&(glam::DMat3::from_mat4(m) * glam::DMat3::from_diagonal(1.0 / all))));
	}
	(t.as_vec3().to_array(), r.normalize().as_quat().to_array(), s.as_vec3().to_array())
}
fn moves(p: &Prim) -> bool {
	let Some(V::Words(o)) = p.prop("xformOpOrder").and_then(|o| o.value.as_ref()) else { return false };
	o.iter().any(|n| p.prop(n.trim_start_matches("!invert!")).is_some_and(|a| a.samples.len() > 1))
}
fn stands(p: &Prim) -> bool {
	p.value("xformOpOrder").is_some_and(|v| !v.words().is_empty())
}

fn is_shape(k: &str) -> bool {
	matches!(k, "Mesh" | "Cube" | "Sphere" | "Cylinder" | "Cylinder_1" | "Cone" | "Capsule" | "Capsule_1" | "Plane" | "Points" | "BasisCurves" | "NurbsCurves" | "HermiteCurves")
}
fn is_light(k: &str) -> bool {
	matches!(k, "SphereLight" | "RectLight" | "DiskLight" | "DistantLight" | "CylinderLight" | "GeometryLight")
}
/// Parts of other things, which never stand in the scene themselves.
fn is_part(k: &str) -> bool {
	matches!(k, "Material" | "Shader" | "NodeGraph" | "GeomSubset" | "SkelAnimation" | "BlendShape" | "Backdrop" | "RenderSettings" | "RenderProduct" | "RenderVar" | "RenderPass") || k.starts_with("Physics") || k.starts_with("Preliminary_")
}
fn shown(p: &Prim) -> bool {
	p.spec == Spec::Def && p.meta("active").and_then(V::yes) != Some(false) && !matches!(p.word("purpose"), Some("guide" | "proxy"))
}
/// Something of the scene is in it.
fn useful(p: &Prim) -> bool {
	shown(p) && !is_part(&p.kind) && (is_shape(&p.kind) || is_light(&p.kind) || matches!(p.kind.as_str(), "Camera" | "Skeleton" | "PointInstancer" | "Xform" | "SkelRoot" | "NurbsPatch" | "Volume") || p.kids.iter().any(useful))
}
fn names(p: &Prim, k: &str) -> Option<String> {
	p.word(k).map(String::from)
}

impl In<'_> {
	fn note(&mut self, s: String) {
		if !self.notes.contains(&s) {
			self.notes.push(s);
		}
	}
	fn frame(&self, code: f64) -> f64 {
		code * self.pace
	}
	fn node(&mut self, name: &str, up: Option<usize>) -> usize {
		let i = self.nodes.len();
		self.nodes.push(json!({ "name": name }));
		match up {
			Some(u) => {
				if self.nodes[u].get("children").is_none() {
					self.nodes[u]["children"] = json!([]);
				}
				self.nodes[u]["children"].as_array_mut().unwrap().push(i.into());
			}
			None => self.roots.push(i),
		}
		i
	}
	fn put(&mut self, i: usize, (t, r, s): Parts) {
		(self.nodes[i]["translation"], self.nodes[i]["rotation"], self.nodes[i]["scale"]) = (json!(t), json!(r), json!(s));
	}
	/// Time codes at which something is looked at: every frame between the first and the last sample.
	fn times<'b>(&self, l: impl Iterator<Item = &'b Prop>) -> Vec<f64> {
		let t: Vec<f64> = l.filter(|p| p.samples.len() > 1).flat_map(|p| p.samples.iter().map(|s| s.0)).collect();
		let (a, b) = t.iter().fold((f64::MAX, f64::MIN), |x, t| (x.0.min(*t), x.1.max(*t)));
		if a >= b {
			return vec![];
		}
		// samples between the frames ask for finer steps
		let step = [1.0, 0.5, 0.25, 0.125].into_iter().find(|s| t.iter().all(|t| { let f = (t - a) * self.pace / s; (f - f.round()).abs() < 1e-3 })).unwrap_or(0.125) / self.pace;
		let n = ((b - a) / step).round() as usize + 1;
		if n > 1 << 20 { vec![] } else { (0..n).map(|k| a + k as f64 * step).collect() }
	}
	fn channel(&mut self, node: usize, path: &str, times: &[f64], keep: &[usize], v: Vec<f32>, comps: usize) {
		let t: Vec<f32> = keep.iter().map(|k| ((self.frame(times[*k]) - self.start) / self.fps) as f32).collect();
		let (a, b) = (self.out.floats(&t, 1), self.out.floats(&v, comps));
		self.samplers.push(json!({ "input": a, "output": b, "interpolation": "LINEAR" }));
		self.channels.push(json!({ "sampler": self.samplers.len() - 1, "target": { "node": node, "path": path } }));
	}
	/// Movement of a node from its place at every time.
	fn motion(&mut self, i: usize, times: &[f64], mut rows: Vec<Parts>, still: Parts) {
		let n = rows.len();
		for f in 1..n {
			if Quat::from_array(rows[f].1).dot(Quat::from_array(rows[f - 1].1)) < 0.0 {
				rows[f].1 = rows[f].1.map(|v| -v);
			}
		}
		let v = |f: usize, p: usize| Vec3::from_array(if p == 0 { rows[f].0 } else { rows[f].2 });
		for (p, name) in [(0, "translation"), (2, "scale")] {
			let size = (0..n).map(|f| v(f, p).length()).fold(1e-3, f32::max);
			let base = Vec3::from_array(if p == 0 { still.0 } else { still.2 });
			if (0..n).all(|f| v(f, p).distance(base) <= 1e-5 * size) {
				continue;
			}
			let keep = thin(n, |k, a, b, t| v(k, p).distance(v(a, p).lerp(v(b, p), t)) <= 1e-4 * size);
			self.channel(i, name, times, &keep, keep.iter().flat_map(|k| v(*k, p).to_array()).collect(), 3);
		}
		let q = |f: usize| Quat::from_array(rows[f].1);
		let off = |a: Quat, b: Quat| 2.0 * (1.0 - a.dot(b).abs()).max(0.0).sqrt();
		if !(0..n).all(|f| off(q(f), Quat::from_array(still.1)) <= 1e-4) {
			let keep = thin(n, |k, a, b, t| q(a).dot(q(b)) > 0.2 && off(q(k), q(a).slerp(q(b), t)) <= 3e-4);
			self.channel(i, "rotation", times, &keep, keep.iter().flat_map(|k| q(*k).to_array()).collect(), 4);
		}
	}

	// ---- the tree
	/// `any`: also what is only a pattern, as the prototypes of an instancer are.
	fn walk(&mut self, p: &Prim, path: &str, up: Option<usize>, c: &Ctx, any: bool) -> Result<()> {
		if !(shown(p) || any && p.meta("active").and_then(V::yes) != Some(false)) || is_part(&p.kind) {
			return Ok(());
		}
		ensure!(c.depth < 500, "'{path}' is nested too deep");
		let mut c = Ctx { depth: c.depth + 1, ..c.clone() };
		if let Some(m) = ["material:binding", "material:binding:preview", "material:binding:full"].iter().find_map(|k| p.targets(k).into_iter().next()) {
			c.material = Some(m);
		}
		if let Some(s) = p.targets("skel:skeleton").into_iter().next() {
			c.skeleton = Some(s);
		}
		c.hidden |= p.word("visibility") == Some("invisible") && p.prop("visibility").is_none_or(|v| v.samples.len() < 2);
		let kids = |s: &mut Self, up: Option<usize>, not: Option<&str>| -> Result<()> { p.kids.iter().filter(|k| Some(k.name.as_str()) != not).try_for_each(|k| s.walk(k, &format!("{path}/{}", k.name), up, &c, false)) };
		if p.kind == "DomeLight" || p.kind == "DomeLight_1" {
			return self.dome(p);
		}
		let known = is_shape(&p.kind) || is_light(&p.kind) || matches!(p.kind.as_str(), "Camera" | "Skeleton" | "PointInstancer" | "Xform" | "SkelRoot" | "NurbsPatch" | "Volume");
		// scopes only sort; so does the root that exporters put round everything
		if made(p) && up.is_none() && !moves(p) {
			let before = self.base;
			self.base = if self.undone { before } else { before * local(p, f64::NAN).0 };
			kids(self, up, None)?;
			self.base = before;
			return Ok(());
		}
		if !known && !stands(p) {
			return kids(self, up, None);
		}
		if matches!(p.kind.as_str(), "NurbsPatch" | "Volume") {
			self.note(format!("'{path}' is a {}, which is not read", p.kind));
			return Ok(());
		}
		// a place with one thing in it that has no place of its own: one object
		let inner: Option<&Prim> = matches!(p.kind.as_str(), "Xform" | "SkelRoot" | "").then(|| {
			let mut l = p.kids.iter().filter(|k| shown(k) && (is_shape(&k.kind) || is_light(&k.kind) || k.kind == "Camera") && !stands(k) && !k.kids.iter().any(useful));
			l.next().filter(|_| l.next().is_none())
		}).flatten();
		let title = names(p, concat!("userProperties:", maker!(), ":object_name")).or_else(|| p.meta("displayName").and_then(V::word).map(String::from)).unwrap_or_else(|| p.name.clone());
		let (m, free) = local(p, f64::NAN);
		let up = if free { None } else { up };
		let base = if free || up.is_some() { DMat4::IDENTITY } else { self.base };
		let i = if let Some(up) = up.filter(|_| p.kind == "Skeleton" && !stands(p)) { up } else {
			let i = self.node(&title, up);
			self.put(i, parts(base * m));
			i
		};
		if c.hidden {
			self.out.hidden.insert(i);
		}
		if self.animation {
			if moves(p) {
				let ops: Vec<&Prop> = p.props.iter().filter(|a| a.name.starts_with("xformOp:")).collect();
				let t = self.times(ops.into_iter());
				let rows: Vec<Parts> = t.iter().map(|t| parts(base * local(p, *t).0)).collect();
				if let Some(first) = rows.first().copied() {
					self.put(i, first);
					self.motion(i, &t, rows, first);
				}
			}
			for v in [Some(p), inner].into_iter().flatten().filter_map(|p| p.prop("visibility")).filter(|v| v.samples.len() > 1) {
				let l = v.samples.iter().map(|s| (self.frame(s.0), s.1.word() == Some("invisible"))).collect();
				self.blink.push((i, l));
			}
		}
		let extra: serde_json::Map<String, Json> = p.props.iter().filter(|a| a.name.starts_with("userProperties:") && !a.name.starts_with(concat!("userProperties:", maker!(), ":"))).filter_map(|a| {
			let k = a.name["userProperties:".len()..].to_string();
			Some((k, match a.value.as_ref()? {
				V::Bool(b) => json!(b),
				V::Int(v) => json!(v),
				V::Num(v) => json!(v),
				V::Word(w) => json!(w),
				V::Tuple(t) => json!(t),
				_ => return None,
			}))
		}).collect();
		if !extra.is_empty() {
			self.nodes[i]["extras"] = extra.into();
		}
		match p.kind.as_str() {
			"Skeleton" => return self.skeleton(p, path, i),
			"PointInstancer" => return self.instancer(p, path, i, &c),
			_ => {}
		}
		let (d, at_path) = inner.map_or((p, path.to_string()), |k| (k, format!("{path}/{}", k.name)));
		let mut dc = c.clone();
		if inner.is_some() {
			if let Some(m) = ["material:binding", "material:binding:preview", "material:binding:full"].iter().find_map(|k| d.targets(k).into_iter().next()) {
				dc.material = Some(m);
			}
			if let Some(s) = d.targets("skel:skeleton").into_iter().next() {
				dc.skeleton = Some(s);
			}
			if d.word("visibility") == Some("invisible") {
				self.out.hidden.insert(i);
			}
		}
		if matches!(d.kind.as_str(), "BasisCurves" | "NurbsCurves" | "HermiteCurves") {
			let k = self.curves(d, &title, &dc);
			self.out.data.insert(i, k);
		} else if is_shape(&d.kind) {
			if let Err(e) = self.shape(d, &at_path, i, &dc) {
				self.note(format!("'{at_path}': {e:#}"));
			}
		} else if is_light(&d.kind) || d.kind == "Camera" {
			let r: DataRef = if d.kind == "Camera" { let c = self.camera(d); self.doc.add(c).into() } else { let l = self.light(d); self.doc.add(l).into() };
			self.out.data.insert(i, r);
			if self.animation {
				self.data_motion(d, r);
			}
		}
		kids(self, Some(i), inner.map(|k| k.name.as_str()))
	}
	fn instancer(&mut self, p: &Prim, path: &str, i: usize, c: &Ctx) -> Result<()> {
		const MOST: usize = 50_000;
		let protos = p.targets("prototypes");
		let get = |k: &str| p.value(k).and_then(V::floats).cloned().unwrap_or_default();
		let (pos, turn, size) = (get("positions"), get("orientations"), get("scales"));
		let which = p.value("protoIndices").and_then(V::ints).cloned().unwrap_or_default();
		let ids = p.value("ids").and_then(V::ints).cloned().unwrap_or_default();
		let gone: FxHashSet<i32> = p.value("invisibleIds").and_then(V::ints).into_iter().flat_map(|v| v.iter().copied()).chain(p.meta("inactiveIds").and_then(V::ints).into_iter().flat_map(|v| v.iter().copied())).collect();
		if which.len() > MOST {
			self.note(format!("'{path}' has {} copies; the first {MOST} were read", which.len()));
		}
		if ["positions", "orientations", "scales"].iter().any(|k| p.prop(k).is_some_and(|a| a.samples.len() > 1)) {
			self.note(format!("the copies of '{path}' stand still; their movement was not read"));
		}
		let stage = self.stage;
		for (k, w) in which.iter().enumerate().take(MOST) {
			if gone.contains(&ids.get(k).copied().unwrap_or(k as i32)) {
				continue;
			}
			let Some((to, proto)) = protos.get(*w as usize).and_then(|t| Some((t, stage.prim(t)?))) else { continue };
			let three = |v: &[f32], or: f32| v.get(k * 3..k * 3 + 3).map_or([or; 3], |v| [v[0], v[1], v[2]]);
			let q = turn.get(k * 4..k * 4 + 4).map_or(Quat::IDENTITY, Quat::from_slice);
			let n = self.node(&format!("{} {k}", proto.name), Some(i));
			self.put(n, (three(&pos, 0.0), if q.length() > 0.1 { q.normalize() } else { Quat::IDENTITY }.to_array(), three(&size, 1.0)));
			self.walk(proto, to, Some(n), c, true)?;
		}
		Ok(())
	}

	// ---- skeletons
	/// Some files have a bone that does nothing, so that shape keys can move.
	fn idle(&self, p: &Prim) -> bool {
		let still = |k: &str| p.value(k).and_then(V::floats).is_none_or(|m| m.as_chunks::<16>().0.iter().all(|m| Mat4::from_cols_array(m).abs_diff_eq(Mat4::IDENTITY, 1e-6)));
		p.value("joints").map_or(0, |j| j.words().len()) < 2 && still("bindTransforms") && still("restTransforms") && self.clip(p).is_none_or(|a| a.value("joints").is_none())
	}
	fn clip(&self, p: &Prim) -> Option<&Prim> {
		p.targets("skel:animationSource").first().and_then(|t| self.stage.prim(t))
	}
	fn skeleton(&mut self, p: &Prim, path: &str, up: usize) -> Result<()> {
		let joints = p.value("joints").map(V::words).unwrap_or_default();
		if joints.is_empty() || self.idle(p) {
			return Ok(());
		}
		let mats = |k: &str| -> Vec<DMat4> { p.value(k).and_then(V::floats).map_or(vec![], |f| f.as_chunks::<16>().0.iter().map(|m| Mat4::from_cols_array(m).as_dmat4()).collect()) };
		let (mut bind, mut rest) = (mats("bindTransforms"), mats("restTransforms"));
		let at: FxHashMap<&str, usize> = joints.iter().enumerate().map(|(i, j)| (j.as_str(), i)).collect();
		let above = |j: &str| -> Option<usize> { std::iter::successors(j.rfind('/').map(|i| &j[..i]), |j| j.rfind('/').map(|i| &j[..i])).find_map(|j| at.get(j).copied()) };
		let parent: Vec<Option<usize>> = joints.iter().map(|j| above(j)).collect();
		ensure!((0..joints.len()).all(|i| parent[i].is_none_or(|p| p < i)), "the joints of '{path}' do not stand behind their parents");
		// one of the two is enough
		if bind.len() != joints.len() {
			ensure!(rest.len() == joints.len(), "the skeleton '{path}' has no places for its joints");
			bind = Vec::with_capacity(joints.len());
			for i in 0..joints.len() {
				bind.push(parent[i].map_or(DMat4::IDENTITY, |p| bind[p]) * rest[i]);
			}
		}
		if rest.len() != joints.len() {
			rest = (0..joints.len()).map(|i| parent[i].map_or(DMat4::IDENTITY, |p| bind[p].inverse()) * bind[i]).collect();
		}
		let mut nodes = Vec::with_capacity(joints.len());
		for (i, j) in joints.iter().enumerate() {
			let n = self.node(j.rsplit('/').next().unwrap_or(j), Some(parent[i].map_or(up, |p| nodes[p])));
			self.put(n, parts(rest[i]));
			nodes.push(n);
		}
		if let Some(l) = p.value(concat!("primvars:", maker!(), ":bone_lengths")).and_then(V::floats).filter(|l| l.len() == nodes.len()) {
			for (n, l) in nodes.iter().zip(l.iter()) {
				self.out.lengths.insert(*n, *l);
			}
		}
		let name = names(p, concat!("userProperties:", maker!(), ":data_name")).or_else(|| p.meta("displayName").and_then(V::word).map(String::from)).unwrap_or_else(|| p.name.clone());
		if let Some(a) = self.clip(p).cloned().filter(|_| self.animation) {
			let order: Vec<Option<usize>> = a.value("joints").map(V::words).unwrap_or_default().iter().map(|j| at.get(j.as_str()).copied()).collect();
			let part = ["translations", "rotations", "scales"].map(|k| a.prop(k));
			let mut t = self.times(part.iter().flatten().copied());
			if t.is_empty() {
				// a pose that stands still
				t = vec![self.start / self.pace];
			}
			let mut rows: Vec<Vec<Parts>> = vec![Vec::with_capacity(t.len()); joints.len()];
			for x in &t {
				let v = part.map(|p| p.and_then(|p| at_time(p, *x)));
				for (k, j) in order.iter().enumerate() {
					let Some(j) = j else { continue };
					let base = parts(rest[*j]);
					let get = |v: &Option<Arc<Vec<f32>>>, n: usize| v.as_ref().and_then(|v| v.get(k * n..k * n + n)).map(<[f32]>::to_vec);
					let q = get(&v[1], 4).map_or(base.1, |q| Quat::from_slice(&q).normalize().to_array());
					rows[*j].push((get(&v[0], 3).map_or(base.0, |v| [v[0], v[1], v[2]]), q, get(&v[2], 3).map_or(base.2, |v| [v[0], v[1], v[2]])));
				}
			}
			for (j, r) in rows.into_iter().enumerate().filter(|r| !r.1.is_empty()) {
				self.motion(nodes[j], &t, r, parts(rest[j]));
			}
		}
		self.skeletons.insert(path.into(), Skeleton { nodes, bind, name, used: false });
		Ok(())
	}
	fn skins(&mut self) {
		let mut skins: Vec<Json> = Vec::new();
		let mut once: FxHashMap<(String, [i64; 16]), usize> = FxHashMap::default();
		for b in std::mem::take(&mut self.bound) {
			let Some(s) = self.skeletons.get_mut(&b.skeleton) else { continue };
			s.used = true;
			let k = (b.skeleton.clone(), b.place.to_cols_array().map(|v| (v * 1e6).round() as i64));
			let n = match once.get(&k) {
				Some(n) => *n,
				None => {
					let f: Vec<f32> = s.bind.iter().flat_map(|m| (m.inverse() * b.place).as_mat4().to_cols_array()).collect();
					let a = self.out.floats(&f, 16);
					skins.push(json!({ "name": s.name, "joints": s.nodes, "inverseBindMatrices": a }));
					once.insert(k, skins.len() - 1);
					skins.len() - 1
				}
			};
			self.nodes[b.node]["skin"] = n.into();
		}
		let mut left: Vec<&String> = self.skeletons.iter().filter(|s| !s.1.used).map(|s| s.0).collect();
		left.sort();
		for k in left {
			let s = &self.skeletons[k];
			let f: Vec<f32> = s.bind.iter().flat_map(|m| m.inverse().as_mat4().to_cols_array()).collect();
			let a = self.out.floats(&f, 16);
			skins.push(json!({ "name": s.name, "joints": s.nodes, "inverseBindMatrices": a }));
		}
		self.out.json["skins"] = skins.into();
	}

	// ---- shapes
	fn shape(&mut self, p: &Prim, path: &str, node: usize, c: &Ctx) -> Result<()> {
		let subs: Vec<&Prim> = p.kids.iter().filter(|k| k.kind == "GeomSubset" && k.word("elementType").is_none_or(|e| e == "face") && matches!(k.word("familyName"), Some("materialBind") | None)).collect();
		let of = |s: &Prim| s.targets("material:binding").into_iter().next();
		let bound: Vec<Option<String>> = std::iter::once(c.material.clone()).chain(subs.iter().map(|s| of(s))).collect();
		let key = |k: &str| p.value(k).and_then(|v| v.floats().map(|f| Arc::as_ptr(f) as usize).or(v.ints().map(|f| Arc::as_ptr(f) as usize)));
		let skeleton = c.skeleton.clone().filter(|s| p.prop("primvars:skel:jointIndices").is_some() && self.stage.prim(s).is_some_and(|k| !self.idle(k)));
		let share = (key("points").unwrap_or(0), key("faceVertexIndices").unwrap_or(0), format!("{bound:?}"));
		if share.0 != 0 && skeleton.is_none() && let Some(m) = self.meshes.get(&share) {
			self.nodes[node]["mesh"] = (*m).into();
			return Ok(());
		}
		let (mut m, normals, corner) = if p.kind == "Mesh" { mesh(p)? } else { (solid(p)?, None, vec![]) };
		m.name = names(p, concat!("userProperties:", maker!(), ":data_name")).or_else(|| p.meta("displayName").and_then(V::word).map(String::from)).unwrap_or_else(|| p.name.clone());
		// ---- surfaces: slot 0 is the mesh, then its parts
		let faces = m.faces();
		let mut slot = vec![0i32; faces];
		if !subs.is_empty() {
			// numbers of the file's faces to ours, for faces that were left out
			let map: FxHashMap<i32, usize> = corner.iter().enumerate().map(|(i, f)| (*f as i32, i)).collect();
			for (k, s) in subs.iter().enumerate() {
				for f in s.value("indices").and_then(V::ints).into_iter().flat_map(|v| v.iter()) {
					if let Some(f) = map.get(f) {
						slot[*f] = k as i32 + 1;
					}
				}
			}
		}
		// only slots that are used, and those that name the same material once
		let mut slots: Vec<Option<String>> = Vec::new();
		let mut to: Vec<i32> = Vec::new();
		for (k, b) in bound.iter().enumerate() {
			let used = slot.contains(&(k as i32));
			to.push(if !used { 0 } else {
				slots.iter().position(|s| s == b).unwrap_or_else(|| {
					slots.push(b.clone());
					slots.len() - 1
				}) as i32
			});
		}
		if slots.len() > 1 {
			m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(slot.iter().map(|s| to[*s as usize]).collect::<Vec<_>>().into()));
		}
		let color = self.colors(p, &mut m, &corner);
		m.attrs.remove(ORDER);
		m.materials = slots.iter().map(|b| match b {
			Some(b) => self.surface(b),
			None => color.map_or(Id::NONE, |c| self.plain(c, m.attrs.contains_key(attr::COLOR))),
		}).collect();
		if m.materials.iter().all(|m| *m == Id::NONE) {
			m.materials.clear();
		}
		let mut r = Ready { mesh: m, normals, weights: vec![] };
		// ---- shape keys
		let targets = p.targets("skel:blendShapeTargets");
		let titles = p.value("skel:blendShapes").map(V::words).unwrap_or_default();
		let basis = |m: &mut Mesh| {
			if m.shape_keys.is_empty() {
				let at = m.positions.clone();
				m.shape_keys.push(ShapeKey { name: "Basis".into(), positions: at, slider_max: 1.0, ..Default::default() });
			}
		};
		// the animation knows a shape by its token, people by its name
		let mut tokens: Vec<String> = Vec::new();
		for (k, t) in targets.iter().enumerate() {
			let Some(b) = self.stage.prim(t) else { continue };
			let Some(o) = b.value("offsets").and_then(V::floats) else { continue };
			basis(&mut r.mesh);
			let mut at = r.mesh.positions.to_vec();
			let which = b.value("pointIndices").and_then(V::ints);
			for (i, d) in o.as_chunks::<3>().0.iter().enumerate() {
				let i = which.map_or(i, |w| w.get(i).map_or(usize::MAX, |i| *i as usize));
				if let Some(p) = at.get_mut(i) {
					*p += Vec3::from_array(*d);
				}
			}
			r.mesh.shape_keys.push(ShapeKey { name: b.meta("displayName").and_then(V::word).unwrap_or(&b.name).to_string(), positions: at.into(), slider_max: 1.0, ..Default::default() });
			tokens.push(titles.get(k).cloned().unwrap_or_else(|| b.name.clone()));
		}
		if !tokens.is_empty()
			&& let Some(a) = c.skeleton.as_ref().and_then(|s| self.stage.prim(s)).and_then(|s| self.clip(s)).cloned()
			&& let Some(w) = a.prop("blendShapeWeights")
		{
			let order = a.value("blendShapes").map(V::words).unwrap_or_default();
			let n = r.mesh.shape_keys.len() - 1;
			let row = |v: Option<Arc<Vec<f32>>>| -> Vec<f32> { tokens.iter().map(|k| order.iter().position(|o| o == k).and_then(|i| v.as_ref()?.get(i).copied()).unwrap_or(0.0)).collect() };
			let t = self.times(std::iter::once(w));
			let first = row(at_time(w, t.first().copied().unwrap_or(f64::NAN)));
			let rows: Vec<Vec<f32>> = t.iter().map(|t| row(at_time(w, *t))).collect();
			for (k, v) in r.mesh.shape_keys[1..].iter_mut().zip(&first) {
				k.value = *v;
				(k.slider_min, k.slider_max) = (k.slider_min.min(*v), k.slider_max.max(*v));
			}
			if self.animation && !rows.is_empty() && n > 0 {
				let keep = thin(rows.len(), |k, a, b, t| (0..n).all(|x| (rows[k][x] - (rows[a][x] + (rows[b][x] - rows[a][x]) * t)).abs() < 1e-4));
				self.channel(node, "weights", &t, &keep, keep.iter().flat_map(|k| rows[*k].clone()).collect(), 1);
			}
		} else if let Some(a) = p.prop("points").filter(|a| a.samples.len() > 1 && self.animation && r.mesh.shape_keys.is_empty()) {
			self.cache(a, path, node, &mut r.mesh, &basis);
		}
		// ---- weights
		if let Some(s) = skeleton {
			self.weights(p, &s, &mut r)?;
			let place = p.value("primvars:skel:geomBindTransform").and_then(V::tuple).filter(|t| t.len() == 16).map_or(DMat4::IDENTITY, DMat4::from_cols_slice);
			self.bound.push(Bound { node, skeleton: s, place });
		}
		let k = self.out.meshes.len();
		if r.weights.is_empty() && self.channels.last().is_none_or(|c| c["target"]["node"] != node || c["target"]["path"] != "weights") {
			self.meshes.insert(share, k);
		}
		self.out.meshes.insert(k, r);
		self.nodes[node]["mesh"] = k.into();
		Ok(())
	}
	/// Points that move from frame to frame become a shape key per sample.
	fn cache(&mut self, a: &Prop, path: &str, node: usize, m: &mut Mesh, basis: &dyn Fn(&mut Mesh)) {
		let n = m.verts() * 3;
		let l: Vec<(f64, &Arc<Vec<f32>>)> = a.samples.iter().filter_map(|s| Some((s.0, s.1.floats().filter(|f| f.len() == n)?))).collect();
		if l.len() != a.samples.len() {
			self.note(format!("'{path}' changes its faces while it moves; only its first shape was read"));
			return;
		}
		if l.len() * n > 120_000_000 {
			self.note(format!("'{path}' moves too much to keep ({} shapes of {} points); only its first shape was read", l.len(), n / 3));
			return;
		}
		// the same shape again and again is no movement
		if l.iter().all(|s| Arc::ptr_eq(s.1, l[0].1) || s.1 == l[0].1) {
			return;
		}
		basis(m);
		for (t, v) in &l[1..] {
			m.shape_keys.push(ShapeKey { name: format!("Frame {}", self.frame(*t)), positions: v.as_chunks::<3>().0.iter().map(|p| Vec3::from_array(*p)).collect::<Vec<_>>().into(), slider_max: 1.0, ..Default::default() });
		}
		let c = l.len() - 1;
		let times: Vec<f64> = l.iter().map(|s| s.0).collect();
		let keep: Vec<usize> = (0..l.len()).collect();
		let v: Vec<f32> = (0..l.len()).flat_map(|k| (0..c).map(move |i| (k == i + 1) as i32 as f32)).collect();
		self.channel(node, "weights", &times, &keep, v, 1);
	}
	fn weights(&mut self, p: &Prim, skeleton: &str, r: &mut Ready) -> Result<()> {
		let own = p.value("skel:joints").map(V::words);
		let all = self.stage.prim(skeleton).and_then(|s| s.value("joints")).map(V::words).unwrap_or_default();
		let to: Vec<usize> = own.map_or_else(|| (0..all.len()).collect(), |l| l.iter().map(|j| all.iter().position(|a| a == j).unwrap_or(0)).collect());
		let (Some(i), Some(w)) = (p.value("primvars:skel:jointIndices").and_then(V::ints), p.value("primvars:skel:jointWeights").and_then(V::floats)) else { return Ok(()) };
		let a = p.prop("primvars:skel:jointIndices").unwrap();
		let each = a.meta("elementSize").and_then(V::num).unwrap_or(1.0).max(1.0) as usize;
		let n = r.mesh.verts();
		// constant: the whole mesh hangs on the same joints
		let same = a.meta("interpolation").and_then(V::word) == Some("constant") || i.len() == each && n > 1;
		ensure!(same || i.len() >= n * each && w.len() >= n * each, "the weights do not fit the points");
		let mut l: FxHashMap<usize, Vec<f32>> = FxHashMap::default();
		for v in 0..n {
			let b = if same { 0 } else { v * each };
			for k in b..(b + each).min(i.len()).min(w.len()) {
				if w[k] > 0.0 && let Some(j) = to.get(i[k] as usize) {
					l.entry(*j).or_insert_with(|| vec![0.0; n])[v] += w[k];
				}
			}
		}
		r.weights = l.into_iter().collect();
		r.weights.sort_by_key(|w| w.0);
		Ok(())
	}
	/// Colours of the points themselves; gives back a single colour if there is only one.
	fn colors(&mut self, p: &Prim, m: &mut Mesh, corner: &[u32]) -> Option<Vec4> {
		let v = p.value("primvars:displayColor")?;
		let one = |v: &[f32]| Vec4::new(v[0], v[1], v[2], 1.0);
		if let V::Tuple(t) = v {
			return (t.len() >= 3).then(|| Vec4::new(t[0] as f32, t[1] as f32, t[2] as f32, 1.0));
		}
		let f = v.floats()?;
		let alpha = p.value("primvars:displayOpacity").and_then(V::floats).filter(|a| a.len() == 1).map_or(1.0, |a| a[0]);
		if f.len() == 3 {
			let c = one(f);
			return Some(Vec4::new(c.x, c.y, c.z, alpha));
		}
		let (d, l) = spread(p, "primvars:displayColor", m, corner, 3)?;
		m.set_attr(attr::COLOR, d, AttrData::Vec4(l.as_chunks::<3>().0.iter().map(|c| one(c)).collect::<Vec<_>>().into()));
		m.active_color = attr::COLOR.into();
		Some(Vec4::ONE)
	}
	fn plain(&mut self, c: Vec4, painted: bool) -> Id<Material> {
		let k = format!("{c:?}{painted}");
		if let Some(m) = self.mats.get(&k) {
			return *m;
		}
		let m = self.doc.add(material(&Look { name: "displayColor".into(), base: c, blend: c.w < 1.0, vertex_color: painted, ..Default::default() }));
		self.mats.insert(k, m);
		m
	}
	fn curves(&mut self, p: &Prim, name: &str, c: &Ctx) -> DataRef {
		let empty = Arc::new(vec![]);
		let pts = p.value("points").and_then(V::floats).unwrap_or(&empty).clone();
		let pts = pts.as_chunks::<3>().0;
		let counts = p.value("curveVertexCounts").and_then(V::ints).cloned().unwrap_or_default();
		let widths = p.value("widths").and_then(V::floats).cloned().unwrap_or_default();
		let half = |i: usize, curve: usize| -> f32 { 0.5 * match widths.len() { 0 => 0.0, 1 => widths[0], n if n == counts.len() => widths[curve], n => widths[i.min(n - 1)] } };
		let thick = (0..pts.len().min(1.max(widths.len()))).map(|i| half(i, i.min(counts.len().saturating_sub(1)))).fold(0.0f32, f32::max);
		let cubic = p.kind != "BasisCurves" || p.word("type").unwrap_or("cubic") == "cubic";
		let basis = p.word("basis").unwrap_or("bezier").to_string();
		let wrap = p.word("wrap").unwrap_or("nonperiodic").to_string();
		let sp = self.sp;
		let mut out = Curve { name: names(p, concat!("userProperties:", maker!(), ":data_name")).unwrap_or_else(|| name.into()), bevel_depth: thick * sp.scale, bevel_resolution: 2, ..Default::default() };
		let mut b = 0;
		for (k, n) in counts.iter().enumerate() {
			let n = (*n).max(0) as usize;
			let Some(l) = pts.get(b..b + n) else { break };
			let at = |i: usize| sp.to_ours(Vec3::from_array(l[i % n]));
			let radius = |i: usize| if thick > 0.0 { half(b + i, k) / thick } else { 1.0 };
			let cyclic = wrap == "periodic";
			let mut s = Spline { kind: SplineKind::Poly, cyclic, ..Default::default() };
			if cubic && basis == "bezier" && p.kind == "BasisCurves" && n >= 4 {
				// knots with their two handles between them
				s.kind = SplineKind::Bezier;
				let knots = if cyclic { n / 3 } else { (n - 1) / 3 + 1 };
				for i in 0..knots {
					let co = at(i * 3);
					let left = if i > 0 || cyclic { at((i * 3 + n - 1) % n) } else { co * 2.0 - at(1) };
					let right = if i * 3 + 1 < n { at(i * 3 + 1) } else { co * 2.0 - left };
					s.points.push(CurvePoint { co, left, right, left_type: CurveHandle::Free, right_type: CurveHandle::Free, radius: radius(i * 3), ..Default::default() });
				}
			} else {
				if cubic && (p.kind == "NurbsCurves" || basis == "bspline") {
					(s.kind, s.order, s.endpoint) = (SplineKind::Nurbs, 4, (p.kind == "NurbsCurves" || wrap == "pinned") && !cyclic);
				} else if cubic {
					// Catmull-Rom goes through its points, as automatic handles do
					s.kind = SplineKind::Bezier;
				}
				s.points = (0..n).map(|i| CurvePoint { co: at(i), radius: radius(i), ..Default::default() }).collect();
				s.fix_handles();
			}
			b += n;
			out.splines.push(s);
		}
		if let Some(m) = &c.material {
			out.materials = vec![self.surface(m)];
		}
		self.doc.add(out).into()
	}

	// ---- lights and cameras
	fn light(&mut self, p: &Prim) -> Light {
		let get = |k: &str| p.num(&format!("inputs:{k}")).or_else(|| p.num(k));
		let pi = std::f64::consts::PI;
		let mut l = Light { name: names(p, concat!("userProperties:", maker!(), ":data_name")).unwrap_or_else(|| p.name.clone()), ..Default::default() };
		let k = self.sp.scale;
		let normal = get("normalize").unwrap_or(0.0) != 0.0;
		let i = get("intensity").unwrap_or(if p.kind == "DistantLight" { 50000.0 } else { 1.0 });
		let r = get("radius").unwrap_or(0.5);
		// intensity is what a surface sends out; with "normalize" it is the whole light instead
		let area = match p.kind.as_str() {
			"RectLight" => {
				(l.kind, l.shape) = (LightKind::Area, AreaShape::Rectangle);
				let (w, h) = (get("width").unwrap_or(1.0), get("height").unwrap_or(1.0));
				(l.size_x, l.size_y) = (w as f32 * k, h as f32 * k);
				w * h
			}
			"DiskLight" => {
				(l.kind, l.shape) = (LightKind::Area, AreaShape::Disk);
				(l.size_x, l.size_y) = (2.0 * r as f32 * k, 2.0 * r as f32 * k);
				pi * r * r
			}
			"CylinderLight" => {
				let h = get("length").unwrap_or(1.0);
				(l.kind, l.shape, l.size_x, l.size_y) = (LightKind::Area, AreaShape::Rectangle, h as f32 * k, 2.0 * r as f32 * k);
				2.0 * pi * r * h
			}
			"DistantLight" => {
				l.kind = LightKind::Sun;
				// that one writes half of the angle
				let a = get("angle").unwrap_or(0.53).to_radians() * if self.kin { 2.0 } else { 1.0 };
				l.angle = a as f32;
				0.0
			}
			_ => {
				let point = p.value("treatAsPoint").and_then(V::yes) == Some(true) || r <= 0.0;
				l.kind = if p.num("inputs:shaping:cone:angle").is_some_and(|a| a < 90.0) || p.num("shaping:cone:angle").is_some_and(|a| a < 90.0) { LightKind::Spot } else { LightKind::Point };
				l.radius = if point { 0.0 } else { r as f32 * k };
				if point { 1.0 } else { 4.0 * pi * r * r }
			}
		};
		l.power = if l.kind == LightKind::Sun {
			// the share of the sky it fills turns brightness into light on the ground
			let share = pi * (l.angle as f64 * 0.5).sin().powi(2);
			i * if self.kin { 4.0 } else if normal || share <= 0.0 { 1.0 } else { share }
		} else {
			i * pi * if normal { 1.0 } else { area } * if self.kin { 1.0 } else { (k * k) as f64 }
		} as f32;
		if l.kind == LightKind::Spot {
			let a = p.num("inputs:shaping:cone:angle").or(p.num("shaping:cone:angle")).unwrap_or(90.0);
			l.spot_size = 2.0 * a.to_radians() as f32;
			l.spot_blend = get("shaping:cone:softness").unwrap_or(0.0).clamp(0.0, 1.0) as f32;
		}
		l.exposure = get("exposure").unwrap_or(0.0) as f32;
		if let Some(c) = p.tuple("inputs:color").or(p.tuple("color")).filter(|c| c.len() == 3) {
			l.color = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32);
		}
		l.use_temperature = get("enableColorTemperature").unwrap_or(0.0) != 0.0;
		l.temperature = get("colorTemperature").unwrap_or(6500.0) as f32;
		l
	}
	fn dome(&mut self, p: &Prim) -> Result<()> {
		let get = |k: &str| p.num(&format!("inputs:{k}")).or_else(|| p.num(k));
		let strength = (get("intensity").unwrap_or(1.0) * get("exposure").unwrap_or(0.0).exp2()) as f32;
		let mut w = World { name: p.name.clone(), kind: WorldKind::Color, color: Vec3::ONE, strength, ..Default::default() };
		if let Some(c) = p.tuple("inputs:color").or(p.tuple("color")).filter(|c| c.len() == 3) {
			w.color = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32);
		}
		if let Some(f) = p.word("inputs:texture:file").or(p.word("texture:file")).filter(|f| !f.is_empty()).map(String::from)
			&& let Some(i) = self.picture(&f, false)
		{
			(w.kind, w.image) = (WorldKind::Hdri, i);
			if w.color != Vec3::ONE {
				w.strength *= w.color.element_sum() / 3.0;
				self.note(format!("the colour of the dome light '{}' only changed its strength", p.name));
			}
			// upright and unturned it looks along another side than ours
			let up = DMat4::from_rotation_x(std::f64::consts::FRAC_PI_2);
			let m = self.base * local(p, f64::NAN).0;
			let m = if self.sp.y_up { up * m * up.inverse() } else { m * up.inverse() };
			w.rotation = (m.x_axis.y.atan2(m.x_axis.x) - std::f64::consts::FRAC_PI_2) as f32;
		}
		let w = self.doc.add(w);
		self.doc.active_scene_mut().world = w;
		self.sky = true;
		Ok(())
	}
	fn camera(&mut self, p: &Prim) -> Camera {
		let k = self.sp.scale;
		let n = |a: &str, or: f64| p.num(a).unwrap_or(or) as f32;
		// lens and film are tenths of a unit; files that wrote plain millimetres look absurd that way
		let mm = |v: f32| v * self.out.scale * 100.0;
		let (mut lens, mut w, mut h) = (mm(n("focalLength", 50.0)), mm(n("horizontalAperture", 20.955)), mm(n("verticalAperture", 15.2908)));
		if !(2.0..=300.0).contains(&w) {
			(lens, w, h) = (n("focalLength", 50.0), n("horizontalAperture", 20.955), n("verticalAperture", 15.2908));
		}
		let mut c = Camera { name: names(p, concat!("userProperties:", maker!(), ":data_name")).unwrap_or_else(|| p.name.clone()), lens: lens.max(0.01), sensor_width: w.max(0.01), sensor_height: h.max(0.01), ..Default::default() };
		let (x, y) = (n("horizontalApertureOffset", 0.0), n("verticalApertureOffset", 0.0));
		if x != 0.0 || y != 0.0 {
			let raw = n("horizontalAperture", 20.955).max(1e-6);
			c.shift = Vec2::new(x / raw, y / raw);
		}
		if p.word("projection") == Some("orthographic") {
			c.kind = CameraKind::Orthographic;
			c.ortho_scale = n("horizontalAperture", 20.955).max(n("verticalAperture", 0.0)) * 0.1 * k;
		}
		if let Some(r) = p.tuple("clippingRange").filter(|r| r.len() == 2) {
			(c.clip_start, c.clip_end) = ((r[0] as f32 * k).max(1e-6), (r[1] as f32 * k).max(1e-5));
		}
		if n("fStop", 0.0) > 0.0 {
			(c.dof.enabled, c.dof.fstop) = (true, n("fStop", 2.8));
			c.dof.distance = n("focusDistance", 10.0) * k;
		}
		c
	}
	fn data_motion(&mut self, p: &Prim, r: DataRef) {
		let k = self.sp.scale as f64;
		// the same step as from the first value to the one in the data
		let first = |a: &str, now: f64| p.num(a).filter(|v| v.abs() > 1e-12).map_or(1.0, |v| now / v);
		let table: Vec<(&str, &'static str, f64)> = if let Some(c) = r.id::<Camera>().and_then(|c| self.doc.cameras.get(c)) {
			vec![("focalLength", "lens", first("focalLength", c.lens as f64)), ("focusDistance", "dof/distance", k), ("fStop", "dof/fstop", 1.0)]
		} else if let Some(l) = r.id::<Light>().and_then(|l| self.doc.lights.get(l)) {
			vec![("inputs:intensity", "power", first("inputs:intensity", l.power as f64)), ("inputs:exposure", "exposure", 1.0), ("inputs:shaping:cone:angle", "spot_size", 2f64.to_radians())]
		} else {
			vec![]
		};
		for (from, to, f) in table {
			let Some(a) = p.prop(from).filter(|a| a.samples.len() > 1) else { continue };
			let l: Vec<(f64, f64)> = a.samples.iter().filter_map(|s| Some((self.frame(s.0), s.1.num()? * f))).collect();
			if l.windows(2).any(|w| (w[0].1 - w[1].1).abs() > 1e-9) {
				self.later.push((r, to, l));
			}
		}
		if let Some(a) = p.prop("inputs:color").filter(|a| a.samples.len() > 1) {
			for (i, to) in ["color/0", "color/1", "color/2"].into_iter().enumerate() {
				let l = a.samples.iter().filter_map(|s| Some((self.frame(s.0), *s.1.tuple()?.get(i)?))).collect();
				self.later.push((r, to, l));
			}
		}
	}

	// ---- surfaces
	fn picture(&mut self, file: &str, color: bool) -> Option<Id<Image>> {
		if let Some(p) = self.pictures.get(&(file.to_string(), color)) {
			return *p;
		}
		let space = if color { ColorSpace::Srgb } else { ColorSpace::Data };
		let name = file.trim_end_matches(']').rsplit(['/', '[']).next().unwrap_or(file).to_string();
		// the first tile stands for the others
		let real = file.replace("<UDIM>", "1001").replace("<udim>", "1001");
		let made = self.files.read(&real).and_then(|b| crate::common::image(self.doc, &name, &b, if real.ends_with(']') { "" } else { &real }, space));
		let made = match made {
			Ok(i) => Some(i),
			Err(e) => {
				self.note(format!("{e:#}"));
				None
			}
		};
		self.pictures.insert((file.into(), color), made);
		made
	}
	/// Where the value of an input comes from: through links to an output of a shader, or to a plain value on the way.
	fn source<'b>(&'b self, p: &'b Prim, name: &str) -> (Option<&'b V>, Option<(&'b Prim, String)>) {
		let (mut at, mut name) = (p, name.to_string());
		for _ in 0..32 {
			let Some(t) = at.targets(&name).into_iter().next() else { return (at.value(&name), None) };
			let Some((path, out)) = t.rsplit_once('.') else { return (None, None) };
			let Some(q) = self.stage.prim(path) else { return (at.value(&name), None) };
			if q.kind == "Shader" && out.starts_with("outputs:") {
				return (None, Some((q, out["outputs:".len()..].to_string())));
			}
			(at, name) = (q, out.to_string());
		}
		(None, None)
	}
	fn surface(&mut self, path: &str) -> Id<Material> {
		if let Some(m) = self.mats.get(path) {
			return *m;
		}
		let stage = self.stage;
		let mut l = Look { name: path.rsplit('/').next().unwrap_or("Material").into(), ..Default::default() };
		if let Some(p) = stage.prim(path) {
			if let Some(n) = names(p, concat!("userProperties:", maker!(), ":data_name")).or_else(|| p.meta("displayName").and_then(V::word).map(String::from)) {
				l.name = n;
			}
			let shader = ["outputs:surface", "outputs:mtlx:surface"].iter().find_map(|k| self.source(p, k).1).map(|s| s.0.clone());
			if let Some(s) = shader {
				self.shader(&s, &mut l);
			}
		} else {
			self.note(format!("the material '{path}' is not in the file"));
		}
		let m = self.doc.add(material(&l));
		self.mats.insert(path.into(), m);
		m
	}
	fn shader(&mut self, s: &Prim, l: &mut Look) {
		let id = s.word("info:id").unwrap_or("").to_string();
		// name in the look, names in the known shaders
		const NAMES: [(&str, &[&str]); 12] = [
			("Base Color", &["diffuseColor", "base_color"]), ("Metallic", &["metallic", "metalness", "base_metalness"]), ("Roughness", &["roughness", "specular_roughness"]),
			("Emission Color", &["emissiveColor", "emission_color", "emissive"]), ("Alpha", &["opacity", "geometry_opacity", "alpha"]), ("Normal", &["normal", "geometry_normal"]),
			("Coat Weight", &["clearcoat", "coat", "coat_weight"]), ("Coat Roughness", &["clearcoatRoughness", "coat_roughness"]), ("IOR", &["ior", "specular_IOR", "specular_ior"]),
			("Transmission Weight", &["transmission", "transmission_weight"]), ("Specular", &["specular"]), ("Clip", &["opacityThreshold", "alpha_cutoff"]),
		];
		if id != "UsdPreviewSurface" && !id.contains("standard_surface") && !id.contains("open_pbr") && !id.contains("gltf_pbr") && !id.contains("UsdPreviewSurface") {
			self.note(format!("material '{}': the shader '{id}' is not known; what has a usual name was read", l.name));
		}
		if id.contains("standard_surface") || id.contains("open_pbr") {
			(l.base, l.roughness) = (Vec4::new(0.8, 0.8, 0.8, 1.0), if id.contains("open") { 0.3 } else { 0.2 });
		} else {
			l.base = Vec4::new(0.18, 0.18, 0.18, 1.0);
		}
		for (input, l_names) in NAMES {
			for n in l_names {
				let full = format!("inputs:{n}");
				if s.prop(&full).is_none() {
					continue;
				}
				let (v, from) = self.source(s, &full);
				let (v, from) = (v.cloned(), from.map(|f| (f.0.clone(), f.1)));
				if let Some(v) = v {
					let c = v.tuple().filter(|t| t.len() >= 3).map(|t| Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32)).or(v.num().map(|v| Vec3::splat(v as f32)));
					let Some(c) = c else { continue };
					match input {
						"Base Color" => l.base = c.extend(l.base.w),
						"Metallic" => l.metallic = c.x,
						"Roughness" => l.roughness = c.x,
						"Emission Color" => l.emission = c,
						"Alpha" => l.base.w = c.x,
						"Coat Weight" => l.coat = c.x,
						"Coat Roughness" => l.coat_roughness = c.x,
						"IOR" => l.ior = c.x,
						"Transmission Weight" => l.transmission = c.x,
						"Specular" => l.specular = c.x,
						"Clip" if c.x > 0.0 => l.clip = Some(c.x),
						_ => {}
					}
				} else if let Some((t, out)) = from {
					self.map(&t, &out, input, l);
				}
			}
		}
		for (k, own) in [("inputs:emission", 1.0f32), ("inputs:emission_luminance", 0.001)] {
			if let Some(e) = s.num(k) {
				l.emission_strength = e as f32 * own;
			}
		}
		if l.emission == Vec3::ZERO && l.maps.iter().any(|m| m.input == "Emission Color") {
			l.emission = Vec3::ONE;
		}
		l.blend = l.clip.is_none() && (l.base.w < 1.0 || l.maps.iter().any(|m| m.input == "Alpha"));
	}
	fn map(&mut self, t: &Prim, out: &str, input: &'static str, l: &mut Look) {
		let id = t.word("info:id").unwrap_or("").to_string();
		if id.contains("normalmap") || id.contains("normal_map") {
			// a node between the picture and the surface
			if let Some((t, out)) = self.source(t, "inputs:in").1.map(|f| (f.0.clone(), f.1)) {
				l.normal_strength = t.num("inputs:scale").unwrap_or(1.0) as f32;
				self.map(&t, &out, input, l);
			}
			return;
		}
		if id.starts_with("UsdPrimvarReader") || id.contains("geompropvalue") {
			if input == "Base Color" {
				l.vertex_color = true;
			}
			return;
		}
		let (file, _) = self.source(t, "inputs:file");
		let Some(file) = file.and_then(V::word).filter(|f| !f.is_empty()).map(String::from) else {
			// colour without a picture: the value it falls back to
			if let Some(c) = t.tuple("inputs:fallback").filter(|c| c.len() >= 3 && input == "Base Color") {
				l.base = Vec4::new(c[0] as f32, c[1] as f32, c[2] as f32, l.base.w);
			} else if id != "UsdUVTexture" {
				let n = format!("material '{}': '{id}' at {input} is not read", l.name);
				self.note(n);
			}
			return;
		};
		let color = matches!(input, "Base Color" | "Emission Color") && t.word("inputs:sourceColorSpace") != Some("raw");
		let Some(i) = self.picture(&file, color) else { return };
		let channel: &'static str = match out { "r" => "r", "g" => "g", "b" => "b", "a" => "a", _ => "" };
		let mut m = Map::new(input, i, channel);
		m.extension = match t.word("inputs:wrapS").or(t.word("inputs:uaddressmode")) { Some("clamp" | "black") => "extend", Some("mirror") => "mirror", _ => "repeat" };
		let four = |k: &str, or: f32| t.tuple(k).filter(|v| v.len() == 4).map_or(Vec4::splat(or), |v| Vec4::new(v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32));
		if input == "Normal" {
			// 2 * v - 1 is how every normal map is read; more or less of it is the strength
			l.normal_strength = four("inputs:scale", 2.0).x / 2.0;
		} else {
			let f = four("inputs:scale", 1.0);
			m.factor = match channel { "r" => Vec4::splat(f.x), "g" => Vec4::splat(f.y), "b" => Vec4::splat(f.z), "a" => Vec4::splat(f.w), _ => f };
		}
		// ---- where on the surface
		let mut from = ["inputs:st", "inputs:texcoord"].iter().find_map(|k| self.source(t, k).1.map(|f| f.0.clone()));
		while let Some(x) = from {
			let id = x.word("info:id").unwrap_or("").to_string();
			if id == "UsdTransform2d" || id.contains("place2d") {
				let two = |k: &str, or: f64| x.tuple(k).filter(|v| v.len() == 2).map_or(Vec2::splat(or as f32), |v| Vec2::new(v[0] as f32, v[1] as f32));
				(m.scale, m.offset, m.rotation) = (two("inputs:scale", 1.0), two(if id == "UsdTransform2d" { "inputs:translation" } else { "inputs:offset" }, 0.0), x.num("inputs:rotation").or(x.num("inputs:rotate")).unwrap_or(0.0).to_radians() as f32);
				from = ["inputs:in", "inputs:texcoord"].iter().find_map(|k| self.source(&x, k).1.map(|f| f.0.clone()));
				continue;
			}
			let (v, _) = self.source(&x, if id.contains("geompropvalue") { "inputs:geomprop" } else { "inputs:varname" });
			if let Some(n) = v.and_then(V::word) {
				m.uv = title(n);
			}
			break;
		}
		// the first map needs no name
		if m.uv == attr::UV {
			m.uv.clear();
		}
		if input == "Emission Color" {
			l.emission_strength = 1.0;
		}
		if !l.maps.iter().any(|x| x.input == input) {
			l.maps.push(m);
		}
	}
}
fn at_time(p: &Prop, t: f64) -> Option<Arc<Vec<f32>>> {
	at(p, t).and_then(|v| v.floats().cloned())
}
/// "st" is what everybody calls the first map.
fn title(n: &str) -> String {
	if n == "st" { uv_name(0) } else { n.to_string() }
}

/// Values of a primvar for each point, face or corner of our mesh.
fn spread(p: &Prim, name: &str, m: &Mesh, faces: &[u32], comps: usize) -> Option<(Domain, Vec<f32>)> {
	let a = p.prop(name)?;
	let v = p.value(name)?;
	let whole;
	let f: &[f32] = match v {
		V::Floats(f, _) => f,
		V::Ints(i) => {
			whole = i.iter().map(|v| *v as f32).collect::<Vec<_>>();
			&whole
		}
		_ => return None,
	};
	let index = p.value(&format!("{name}:indices")).and_then(V::ints);
	let n = index.map_or(f.len() / comps, |i| i.len());
	let corners = m.corners();
	let how = a.meta("interpolation").and_then(V::word).unwrap_or(if n == m.verts() { "vertex" } else if n == corners { "faceVarying" } else { "constant" });
	let given = p.value("faceVertexCounts").and_then(V::ints).map_or(0, |c| c.len());
	let domain = match how { "vertex" | "varying" if n >= m.verts() => Domain::Vertex, "faceVarying" if n >= corners => Domain::Corner, "uniform" if n >= given.min(faces.len()) => Domain::Face, "constant" => return None, _ => return None };
	let get = |k: usize, o: &mut Vec<f32>| {
		let k = index.map_or(k, |i| i[k].max(0) as usize);
		(0..comps).for_each(|c| o.push(f.get(k * comps + c).copied().unwrap_or(0.0)));
	};
	let mut o = Vec::new();
	match domain {
		Domain::Vertex => (0..m.verts()).for_each(|k| get(k, &mut o)),
		Domain::Face => faces.iter().for_each(|k| get(*k as usize, &mut o)),
		_ => {
			let order = m.attrs.get(ORDER).and_then(|a| if let AttrData::I32(l) = &a.data { Some(l) } else { None });
			(0..corners).for_each(|k| get(order.map_or(k, |o| o[k] as usize), &mut o));
		}
	}
	Some((domain, o))
}
/// Corner of the file for every corner of ours, while a mesh is made.
const ORDER: &str = ".usd_corner";
/// The mesh, its normals, and the number each of its faces has in the file.
fn mesh(p: &Prim) -> Result<(Mesh, Option<Vec<Vec3>>, Vec<u32>)> {
	let pts = p.value("points").and_then(V::floats).context("a mesh without points")?;
	let pos: Vec<Vec3> = pts.as_chunks::<3>().0.iter().map(|p| Vec3::from_array(*p)).collect();
	let counts = p.value("faceVertexCounts").and_then(V::ints).cloned().unwrap_or_default();
	let index = p.value("faceVertexIndices").and_then(V::ints).cloned().unwrap_or_default();
	let holes: FxHashSet<i32> = p.value("holeIndices").and_then(V::ints).into_iter().flat_map(|h| h.iter().copied()).collect();
	let flip = p.word("orientation") == Some("leftHanded");
	let (mut off, mut cv, mut from, mut order) = (vec![0u32], Vec::with_capacity(index.len()), Vec::with_capacity(counts.len()), Vec::with_capacity(index.len()));
	let mut lines: Vec<[u32; 2]> = Vec::new();
	let mut b = 0usize;
	for (k, n) in counts.iter().enumerate() {
		let n = (*n).max(0) as usize;
		let f = index.get(b..b + n).context("the faces of the mesh end early")?;
		ensure!(f.iter().all(|v| *v >= 0 && (*v as usize) < pos.len()), "a face points to a point that is not there");
		if n == 2 && f[0] != f[1] {
			lines.push([f[0] as u32, f[1] as u32]);
		}
		if n > 2 && (0..n).all(|i| f[i] != f[(i + 1) % n]) && !holes.contains(&(k as i32)) {
			for i in 0..n {
				// a turned face still starts at its first corner
				let i = if flip { (n - i) % n } else { i };
				cv.push(f[i] as u32);
				order.push((b + i) as i32);
			}
			off.push(cv.len() as u32);
			from.push(k as u32);
		}
		b += n;
	}
	let same = order.iter().enumerate().all(|(i, o)| i as i32 == *o);
	let mut m = Mesh { positions: pos.into(), face_offsets: off.into(), corner_verts: cv.into(), ..Default::default() };
	m.rebuild_edges(&lines);
	if !same {
		m.set_attr(ORDER, Domain::Corner, AttrData::I32(order.into()));
	}
	// ---- maps and other values
	let mut first = String::new();
	for a in p.props.iter().filter(|a| a.name.starts_with("primvars:") && a.ty.ends_with("[]")) {
		let n = &a.name["primvars:".len()..];
		if n.ends_with(":indices") || n.starts_with("skel:") || n.starts_with(concat!(maker!(), ":")) || matches!(n, "normals" | "displayColor" | "displayOpacity" | "widths" | "tangents" | "bitangents" | "arnold") {
			continue;
		}
		let (comps, whole) = shape(&a.ty);
		let Some((d, v)) = (comps <= 4).then(|| spread(p, &a.name, &m, &from, comps)).flatten() else { continue };
		let uv = a.ty.starts_with("texCoord2") || comps == 2 && (n == "st" || n.to_lowercase().starts_with("uv"));
		if uv {
			// a map lives on corners
			let l: Vec<Vec2> = v.as_chunks::<2>().0.iter().map(|v| Vec2::from_array(*v)).collect();
			let l: Vec<Vec2> = match d {
				Domain::Vertex => m.corner_verts.iter().map(|c| l[*c as usize]).collect(),
				Domain::Face => (0..m.faces()).flat_map(|f| std::iter::repeat_n(l[f], m.face_range(f).len())).collect(),
				_ => l,
			};
			let n = title(n);
			if first.is_empty() || n == attr::UV {
				first = n.clone();
			}
			m.set_attr(&n, Domain::Corner, AttrData::Vec2(l.into()));
			continue;
		}
		let data = match comps {
			1 if a.ty == "bool[]" => AttrData::Bool(v.iter().map(|v| (*v != 0.0) as u8).collect::<Vec<_>>().into()),
			1 if whole => AttrData::I32(v.iter().map(|v| *v as i32).collect::<Vec<_>>().into()),
			1 => AttrData::F32(v.into()),
			2 => AttrData::Vec2(v.as_chunks::<2>().0.iter().map(|v| Vec2::from_array(*v)).collect::<Vec<_>>().into()),
			3 => AttrData::Vec3(v.as_chunks::<3>().0.iter().map(|v| Vec3::from_array(*v)).collect::<Vec<_>>().into()),
			_ => AttrData::Vec4(v.as_chunks::<4>().0.iter().map(|v| Vec4::from_array(*v)).collect::<Vec<_>>().into()),
		};
		m.set_attr(n, d, data);
	}
	m.active_uv = first;
	// ---- creases: runs of points, with one value for the run or one for every edge of it
	if let (Some(i), Some(l), Some(s)) = (p.value("creaseIndices").and_then(V::ints), p.value("creaseLengths").and_then(V::ints), p.value("creaseSharpnesses").and_then(V::floats)) {
		let each = s.len() != l.len();
		let (mut b, mut e) = (0usize, 0usize);
		let mut table: FxHashMap<[u32; 2], f32> = FxHashMap::default();
		for (r, n) in l.iter().enumerate() {
			let n = (*n).max(0) as usize;
			for k in 1..n {
				let (Some(x), Some(y)) = (i.get(b + k - 1), i.get(b + k)) else { break };
				let (x, y) = (*x as u32, *y as u32);
				table.insert([x.min(y), x.max(y)], s.get(if each { e } else { r }).copied().unwrap_or(0.0));
				e += 1;
			}
			b += n;
		}
		let l: Vec<f32> = m.edges.iter().map(|e| table.get(&[e[0].min(e[1]), e[0].max(e[1])]).map_or(0.0, |s| (s.max(0.0) / 10.0).sqrt().min(1.0))).collect();
		if l.iter().any(|v| *v > 0.0) {
			m.set_attr(attr::CREASE, Domain::Edge, AttrData::F32(l.into()));
		}
	}
	if let (Some(i), Some(s)) = (p.value("cornerIndices").and_then(V::ints), p.value("cornerSharpnesses").and_then(V::floats)) {
		let mut l = vec![0.0f32; m.verts()];
		for (i, s) in i.iter().zip(s.iter()) {
			if let Some(v) = l.get_mut(*i as usize) {
				*v = (s.max(0.0) / 10.0).sqrt().min(1.0);
			}
		}
		m.set_attr(attr::CREASE_VERT, Domain::Vertex, AttrData::F32(l.into()));
	}
	// ---- normals; a surface that will be divided has none
	let smooth = p.word("subdivisionScheme").unwrap_or("catmullClark") != "none";
	let mut normals = None;
	if let Some(name) = ["primvars:normals", "normals"].into_iter().find(|n| p.value(n).is_some()).filter(|_| !smooth) {
		if let Some((d, v)) = spread(p, name, &m, &from, 3) {
			let v: Vec<Vec3> = v.as_chunks::<3>().0.iter().map(|v| Vec3::from_array(*v).normalize_or_zero()).collect();
			normals = Some(match d {
				Domain::Vertex => m.corner_verts.iter().map(|c| v[*c as usize]).collect(),
				Domain::Face => (0..m.faces()).flat_map(|f| std::iter::repeat_n(v[f], m.face_range(f).len())).collect(),
				_ => v,
			});
		}
	} else if !smooth {
		m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1u8; m.faces()].into()));
	}
	Ok((m, normals, from))
}
/// Balls, boxes and the like, and points without faces.
fn solid(p: &Prim) -> Result<Mesh> {
	use r3d_geom::prim;
	let n = |k: &str, or: f64| p.num(k).unwrap_or(or) as f32;
	let smooth = |mut m: Mesh| {
		prim::shade(&mut m, true);
		m
	};
	let mut m = match p.kind.as_str() {
		"Cube" => prim::cube(n("size", 2.0)),
		"Sphere" => smooth(prim::uv_sphere(n("radius", 1.0), 48, 24)),
		"Cylinder" => prim::cone(n("radius", 1.0), n("radius", 1.0), n("height", 2.0), 48, true),
		"Cylinder_1" => prim::cone(n("radiusBottom", 1.0), n("radiusTop", 1.0), n("height", 2.0), 48, true),
		"Cone" => prim::cone(n("radius", 1.0), 0.0, n("height", 2.0), 48, true),
		"Capsule" => smooth(prim::capsule(n("radius", 0.5), n("height", 1.0), 48, 12)),
		"Capsule_1" => smooth(prim::capsule(n("radiusBottom", 0.5), n("height", 1.0), 48, 12)),
		"Plane" => {
			let mut m = prim::plane(1.0);
			let s = Vec3::new(n("width", 2.0), n("length", 2.0), 1.0);
			m.positions.make_mut().iter_mut().for_each(|p| *p *= s);
			m
		}
		_ => {
			let pts = p.value("points").and_then(V::floats).context("no points")?;
			return Ok(Mesh { positions: pts.as_chunks::<3>().0.iter().map(|p| Vec3::from_array(*p)).collect::<Vec<_>>().into(), face_offsets: vec![0].into(), ..Default::default() });
		}
	};
	// ours stand along Z
	let turn = match p.word("axis").unwrap_or("Z") { "X" => Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), "Y" => Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2), _ => Quat::IDENTITY };
	if turn != Quat::IDENTITY && !matches!(p.kind.as_str(), "Cube" | "Sphere") {
		m.positions.make_mut().iter_mut().for_each(|p| *p = turn * *p);
	}
	Ok(m)
}
