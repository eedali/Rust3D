//! FBX scenes become ordinary objects. The tree, skeletons and movement travel through the glTF reader; meshes keep their
//! polygons, creases and hard edges.
use super::TICKS;
use super::file::{Node, Prop};
use crate::common::{Look, Map, material};
use crate::gltf_in::{Given, Ready, Settings, read_given, uv_name};
use crate::gltf_out::thin;
use anyhow::{Context, Result, ensure};
use glam::{DMat4, DQuat, DVec3, Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Camera, CameraKind, ColorSpace, Document, Domain, Id, Image, Light, LightKind, Material, Mesh, Object, ShapeKey, attr};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Values of a `Properties70` block by name.
struct Props<'a>(FxHashMap<&'a str, &'a [Prop]>);
impl<'a> Props<'a> {
	fn of(n: &'a Node) -> Props<'a> {
		Props(n.get("Properties70").into_iter().flat_map(|p| p.all("P")).filter_map(|p| Some((p.props.first()?.str()?, p.props.get(4..)?))).collect())
	}
	fn num(&self, k: &str) -> Option<f64> {
		self.0.get(k)?.first()?.f64()
	}
	fn v3(&self, k: &str) -> Option<DVec3> {
		let v = self.0.get(k)?;
		Some(DVec3::new(v.first()?.f64()?, v.get(1)?.f64()?, v.get(2)?.f64()?))
	}
	fn text(&self, k: &str) -> Option<&'a str> {
		self.0.get(k)?.first()?.str()
	}
}
fn clean(s: &str) -> String {
	let s = s.split('\0').next().unwrap_or("");
	// names of referenced files: "rig:Hand"
	s.trim().to_string()
}

struct Model<'a> {
	id: i64,
	name: String,
	kind: &'a str,
	parent: Option<usize>,
	/// how the parts of its place go together
	order: i64,
	t: DVec3,
	r: DVec3,
	s: DVec3,
	pre: DQuat,
	post: DQuat,
	offsets: [DVec3; 4],
	/// moves the geometry but not the children
	geometric: DMat4,
	node: &'a Node,
}
fn euler(r: DVec3, order: i64) -> DQuat {
	let (x, y, z) = (DQuat::from_rotation_x(r.x.to_radians()), DQuat::from_rotation_y(r.y.to_radians()), DQuat::from_rotation_z(r.z.to_radians()));
	match order {
		1 => y * z * x,
		2 => x * z * y,
		3 => z * x * y,
		4 => y * x * z,
		5 => x * y * z,
		_ => z * y * x,
	}
}
impl Model<'_> {
	fn local(&self, t: DVec3, r: DVec3, s: DVec3) -> DMat4 {
		let m = DMat4::from_translation;
		let [ro, rp, so, sp] = self.offsets;
		m(t + ro + rp) * DMat4::from_quat(self.pre * euler(r, self.order) * self.post.inverse()) * m(so + sp - rp) * DMat4::from_scale(s) * m(-sp)
	}
	fn still(&self) -> DMat4 {
		self.local(self.t, self.r, self.s)
	}
}

/// One moving number: keys with cubic pieces between them.
struct Curve {
	t: Vec<i64>,
	v: Vec<f64>,
	/// 2 constant, 4 straight, 8 smooth; slope to the right, slope that arrives at the next key
	how: Vec<(i64, f64, f64)>,
}
impl Curve {
	fn of(n: &Node) -> Option<Curve> {
		let (t, v) = (n.ints("KeyTime"), n.doubles("KeyValueFloat"));
		if t.is_empty() || t.len() != v.len() {
			return None;
		}
		let (flags, data, count) = (n.ints("KeyAttrFlags"), n.doubles("KeyAttrDataFloat"), n.ints("KeyAttrRefCount"));
		let mut how = Vec::with_capacity(t.len());
		for (k, c) in count.iter().enumerate() {
			let f = flags.get(k).copied().unwrap_or(4);
			let d = |i: usize| data.get(k * 4 + i).copied().unwrap_or(0.0);
			how.extend(std::iter::repeat_n((f, d(0), d(1)), (*c).clamp(0, t.len() as i64) as usize));
		}
		how.resize(t.len(), (4, 0.0, 0.0));
		Some(Curve { t, v, how })
	}
	fn at(&self, t: i64) -> f64 {
		let i = self.t.partition_point(|k| *k <= t);
		if i == 0 {
			return self.v[0];
		}
		let i = i - 1;
		if i + 1 == self.t.len() {
			return self.v[i];
		}
		let d = (self.t[i + 1] - self.t[i]) as f64;
		let x = (t - self.t[i]) as f64 / d;
		let (a, b) = (self.v[i], self.v[i + 1]);
		let (f, r, l) = self.how[i];
		if f & 2 != 0 {
			// the bit beside it: the value of the next key already
			return if f & 0x100 != 0 && x > 0.0 { b } else { a };
		}
		if f & 8 == 0 {
			return a + (b - a) * x;
		}
		let s = d / TICKS;
		let (p, q) = (r * s, l * s);
		let (x2, x3) = (x * x, x * x * x);
		a * (2.0 * x3 - 3.0 * x2 + 1.0) + p * (x3 - 2.0 * x2 + x) + b * (3.0 * x2 - 2.0 * x3) + q * (x3 - x2)
	}
}

struct Scene<'a> {
	objects: FxHashMap<i64, &'a Node>,
	/// what is connected under something: (child, property)
	under: FxHashMap<i64, Vec<(i64, &'a str)>>,
	/// the other way: (parent, property)
	over: FxHashMap<i64, Vec<(i64, &'a str)>>,
	dir: PathBuf,
	/// usual values by kind of object: ("Material", "FbxSurfacePhong", values)
	usual: Vec<(&'a str, &'a str, &'a Node)>,
}
impl<'a> Scene<'a> {
	fn props(&self, n: &'a Node) -> Props<'a> {
		let sub = Scene::kind(n);
		let t = self.usual.iter().find(|t| t.0 == n.name && (n.name != "NodeAttribute" || t.1.strip_prefix("Fbx") == Some(sub)));
		let p = Props::of(n);
		t.map_or(Props(Default::default()), |t| Props::of(t.2)).0.into_iter().fold(p, |mut p, (k, v)| {
			p.0.entry(k).or_insert(v);
			p
		})
	}
	fn kids(&self, id: i64) -> impl Iterator<Item = (&'a Node, i64, &'a str)> {
		self.under.get(&id).into_iter().flatten().filter_map(|(c, p)| Some((*self.objects.get(c)?, *c, *p)))
	}
	fn kind(n: &'a Node) -> &'a str {
		n.props.get(2).and_then(Prop::str).unwrap_or("")
	}
}

pub fn read(doc: &mut Document, path: &Path, set: &Settings) -> Result<(Vec<Id<Object>>, Vec<String>)> {
	let b = std::fs::read(path).with_context(|| path.display().to_string())?;
	let (root, _) = super::file::read(&b)?;
	drop(b);
	let mut notes = Vec::new();
	let s = Scene { objects: root.get("Objects").into_iter().flat_map(|o| &o.kids).filter_map(|n| Some((n.props.first()?.i64()?, n))).collect(), under: Default::default(), over: Default::default(), dir: path.parent().map(Path::to_path_buf).unwrap_or_default(), usual: root.get("Definitions").into_iter().flat_map(|d| d.all("ObjectType")).filter_map(|o| Some((o.props.first()?.str()?, o))).flat_map(|(k, o)| o.all("PropertyTemplate").filter_map(move |t| Some((k, t.props.first()?.str()?, t)))).collect() };
	let mut s = s;
	for c in root.get("Connections").into_iter().flat_map(|c| c.all("C")) {
		let (Some(a), Some(b)) = (c.props.get(1).and_then(Prop::i64), c.props.get(2).and_then(Prop::i64)) else { continue };
		let p = c.props.get(3).and_then(Prop::str).unwrap_or("");
		s.under.entry(b).or_default().push((a, p));
		s.over.entry(a).or_default().push((b, p));
	}
	// ---- axes and units
	let g = root.get("GlobalSettings").map(Props::of).unwrap_or(Props(Default::default()));
	let y_up = g.num("UpAxis").unwrap_or(1.0) as i32 != 2;
	let unit = g.num("UnitScaleFactor").filter(|u| *u > 0.0).unwrap_or(1.0) / 100.0;
	const RATES: [f64; 19] = [0.0, 120.0, 100.0, 60.0, 50.0, 48.0, 30.0, 30.0, 29.97, 29.97, 25.0, 24.0, 1000.0, 23.976, 0.0, 96.0, 72.0, 59.94, 119.88];
	let mode = g.num("TimeMode").unwrap_or(0.0) as usize;
	let fps = if mode == 14 { g.num("CustomFrameRate").unwrap_or(24.0) } else { RATES.get(mode).copied().unwrap_or(0.0) };
	let fps = if fps > 0.0 && fps < 1000.0 { fps } else { 30.0 };

	// ---- the tree
	let mut models: Vec<Model> = Vec::new();
	for (id, n) in s.objects.iter().filter(|o| o.1.name == "Model") {
		let p = s.props(n);
		let one = |k: &str, or: DVec3| p.v3(k).unwrap_or(or);
		let turns = p.num("RotationActive").unwrap_or(0.0) != 0.0;
		let q = |k: &str| if turns { euler(one(k, DVec3::ZERO), 0) } else { DQuat::IDENTITY };
		models.push(Model {
			id: *id,
			name: clean(n.props.get(1).and_then(Prop::str).unwrap_or("")),
			kind: Scene::kind(n),
			parent: None,
			order: if turns { p.num("RotationOrder").unwrap_or(0.0) as i64 } else { 0 },
			t: one("Lcl Translation", DVec3::ZERO),
			r: one("Lcl Rotation", DVec3::ZERO),
			s: one("Lcl Scaling", DVec3::ONE),
			pre: q("PreRotation"),
			post: q("PostRotation"),
			offsets: ["RotationOffset", "RotationPivot", "ScalingOffset", "ScalingPivot"].map(|k| one(k, DVec3::ZERO)),
			geometric: DMat4::from_translation(one("GeometricTranslation", DVec3::ZERO)) * DMat4::from_quat(euler(one("GeometricRotation", DVec3::ZERO), 0)) * DMat4::from_scale(one("GeometricScaling", DVec3::ONE)),
			node: n,
		});
	}
	// the order of the file, not of the table
	models.sort_by_key(|m| m.id);
	let order: FxHashMap<i64, usize> = root.get("Objects").into_iter().flat_map(|o| &o.kids).filter_map(|n| n.props.first()?.i64()).enumerate().map(|(i, id)| (id, i)).collect();
	models.sort_by_key(|m| order.get(&m.id).copied().unwrap_or(usize::MAX));
	let at: FxHashMap<i64, usize> = models.iter().enumerate().map(|(i, m)| (m.id, i)).collect();
	for m in models.iter_mut() {
		m.parent = s.over.get(&m.id).into_iter().flatten().find_map(|(p, how)| at.get(p).copied().filter(|_| how.is_empty()));
	}
	ensure!(!models.is_empty(), "the file has no objects");
	for i in 0..models.len() {
		ensure!(std::iter::successors(models[i].parent, |p| models[*p].parent).take(models.len() + 1).count() <= models.len(), "the objects of the file are parented in a circle");
	}
	let roots: Vec<usize> = (0..models.len()).filter(|i| models[*i].parent.is_none()).collect();
	// Z-up programs hide the change of axes and units in the place of every root. Undo it there; elsewhere the data changes.
	let real: Vec<&Model> = roots.iter().map(|r| &models[*r]).filter(|m| !matches!(m.kind, "Camera" | "Light")).collect();
	let most = |f: &dyn Fn(&Model) -> bool| !real.is_empty() && real.iter().filter(|m| f(m)).count() * 2 > real.len();
	let flat = DQuat::from_rotation_x(-std::f64::consts::FRAC_PI_2);
	let turned = y_up && most(&|m| (m.pre * euler(m.r, m.order) * m.post.inverse()).dot(flat).abs() > 1.0 - 1e-6);
	let scaled = (unit - 1.0).abs() > 1e-6 && most(&|m| (m.s.abs() * unit - 1.0).abs().max_element() < 1e-3);
	let mut out = Given::new();
	out.y_up = y_up && !turned;
	out.scale = if scaled { 1.0 } else { unit as f32 };
	out.fps = Some(fps);
	let head = DMat4::from_scale(DVec3::splat(if scaled { unit } else { 1.0 })) * if turned { DMat4::from_quat(flat.inverse()) } else { DMat4::IDENTITY };

	// ---- what hangs on every node
	let looks = std::cell::RefCell::new(FxHashMap::<i64, Id<Material>>::default());
	let mut pictures: FxHashMap<(i64, bool), Option<Id<Image>>> = FxHashMap::default();
	// lights and cameras look along another axis: their node gets a last turn
	let mut fix: Vec<DMat4> = vec![DMat4::IDENTITY; models.len()];
	let mut nodes: Vec<serde_json::Value> = models.iter().map(|m| json!({ "name": m.name })).collect();
	let mut shapes: FxHashMap<(i64, Vec<Id<Material>>), usize> = FxHashMap::default();
	let mut skins: Vec<serde_json::Value> = Vec::new();
	let bones: FxHashSet<usize> = (0..models.len()).filter(|i| models[*i].kind == "LimbNode" || models[*i].kind == "Limb").collect();
	let posed: FxHashMap<i64, DMat4> = s.objects.values().filter(|o| o.name == "Pose").flat_map(|p| p.all("PoseNode")).filter_map(|p| Some((p.value("Node")?.i64()?, matrix(&p.doubles("Matrix"))?))).collect();
	let world: Vec<DMat4> = (0..models.len()).map(|i| std::iter::successors(Some(i), |p| models[*p].parent).fold(DMat4::IDENTITY, |m, p| models[p].still() * m)).collect();
	// where each bone was when a mesh was bound to it
	let mut rest: FxHashMap<usize, DMat4> = FxHashMap::default();
	for i in 0..models.len() {
		let m = &models[i];
		for (n, id, _) in s.kids(m.id) {
			match (n.name.as_str(), Scene::kind(n)) {
				("NodeAttribute", "Light") => {
					let l = light(&s.props(n), &m.name);
					out.data.insert(i, doc.add(l).into());
					fix[i] = DMat4::from_rotation_x(-std::f64::consts::FRAC_PI_2);
				}
				("NodeAttribute", "Camera") => {
					let c = camera(&s.props(n), &m.name, unit as f32);
					out.data.insert(i, doc.add(c).into());
					fix[i] = DMat4::from_rotation_y(-std::f64::consts::FRAC_PI_2);
				}
				("Geometry", "Mesh") => {
					let mats: Vec<Id<Material>> = s.kids(m.id).filter(|k| k.0.name == "Material").map(|(n, id, _)| {
						if let Some(m) = looks.borrow().get(&id) {
							return *m;
						}
						let l = surface(doc, &s, n, id, &mut pictures, &mut notes);
						let made = doc.add(material(&l));
						looks.borrow_mut().insert(id, made);
						made
					}).collect();
					let deform: Vec<(&Node, i64)> = s.kids(id).filter(|k| k.0.name == "Deformer").map(|k| (k.0, k.1)).collect();
					let skin = deform.iter().find(|d| Scene::kind(d.0) == "Skin");
					if skin.is_none() && let Some(k) = shapes.get(&(id, mats.clone())) {
						nodes[i]["mesh"] = (*k).into();
						continue;
					}
					let mut r = match mesh(n, &m.name, &s, &deform) {
						Ok(Some(r)) => r,
						Ok(None) => continue,
						Err(e) => {
							notes.push(format!("mesh '{}': {e:#}", m.name));
							continue;
						}
					};
					let used = r.mesh.ints(attr::MATERIAL).map_or(1, |v| v.iter().max().copied().unwrap_or(0).max(0) as usize + 1);
					r.mesh.materials = mats.clone();
					if used > r.mesh.materials.len() && !r.mesh.materials.is_empty() {
						r.mesh.materials.resize(used, Id::NONE);
					}
					if m.geometric != DMat4::IDENTITY {
						warp(&mut r, m.geometric.as_mat4());
					}
					// ---- the skeleton
					if let Some((_, id)) = skin {
						let (mut joints, mut bind) = (Vec::new(), Vec::new());
						for (c, id, _) in s.kids(*id).filter(|k| k.0.name == "Deformer") {
							let Some(b) = s.kids(id).find_map(|k| at.get(&k.1).copied()) else { continue };
							let link = matrix(&c.doubles("TransformLink")).unwrap_or(world[b]);
							let from = matrix(&c.doubles("Transform")).unwrap_or(link.inverse() * world[i]);
							let (at, w) = (c.ints("Indexes"), c.doubles("Weights"));
							let mut all = vec![0.0f32; r.mesh.verts()];
							for (v, w) in at.iter().zip(&w) {
								if let Some(x) = all.get_mut(*v as usize) {
									*x += *w as f32;
								}
							}
							r.weights.push((joints.len(), all));
							joints.push(b);
							bind.push(from * m.geometric.inverse());
							rest.entry(b).or_insert(link);
						}
						if !joints.is_empty() {
							// the other bones of the same skeleton move along
							let top = |b: usize| std::iter::successors(Some(b), |p| models[*p].parent.filter(|p| bones.contains(p))).last().unwrap();
							let tops: FxHashSet<usize> = joints.iter().map(|j| top(*j)).collect();
							let bound = rest[&joints[0]] * bind[0];
							for b in (0..models.len()).filter(|b| bones.contains(b) && tops.contains(&top(*b)) && !joints.contains(b)).collect::<Vec<_>>() {
								let last = !models.iter().any(|m| m.parent == Some(b));
								if last && models[b].name.to_lowercase().ends_with("_end") {
									continue;
								}
								let r = *rest.entry(b).or_insert_with(|| posed.get(&models[b].id).copied().unwrap_or(world[b]));
								joints.push(b);
								bind.push(r.inverse() * bound);
							}
							let f: Vec<f32> = bind.iter().flat_map(|b| b.as_mat4().to_cols_array()).collect();
							let a = out.floats(&f, 16);
							let holder = models[top(joints[0])].parent.map_or("Armature".to_string(), |p| models[p].name.clone());
							skins.push(json!({ "name": holder, "joints": joints, "inverseBindMatrices": a }));
							nodes[i]["skin"] = (skins.len() - 1).into();
						}
					}
					let k = out.meshes.len();
					let shared = nodes[i].get("skin").is_none();
					out.meshes.insert(k, r);
					if shared {
						shapes.insert((id, mats), k);
					}
					nodes[i]["mesh"] = k.into();
				}
				("Geometry", k @ ("NurbsCurve" | "NurbsSurface" | "Line" | "Patch" | "TrimNurbsSurface")) => notes.push(format!("'{}' is a {k}, which is not read", m.name)),
				_ => {}
			}
		}
	}
	// skeletons without a mesh, as motion libraries send them
	let known: FxHashSet<usize> = skins.iter().flat_map(|s| s["joints"].as_array().unwrap()).filter_map(|j| j.as_u64()).map(|j| j as usize).collect();
	let top = |b: usize| std::iter::successors(Some(b), |p| models[*p].parent.filter(|p| bones.contains(p))).last().unwrap();
	let have: FxHashSet<usize> = known.iter().map(|k| top(*k)).collect();
	let mut free: Vec<usize> = bones.iter().copied().filter(|b| top(*b) == *b && !have.contains(b)).collect();
	free.sort_unstable();
	for t in free {
		let mut l: Vec<usize> = bones.iter().copied().filter(|b| top(*b) == t).collect();
		l.sort_unstable();
		let base = models[t].parent.map_or(DMat4::IDENTITY, |p| world[p]);
		let f: Vec<f32> = l.iter().flat_map(|b| (posed.get(&models[*b].id).copied().unwrap_or(world[*b]).inverse() * base).as_mat4().to_cols_array()).collect();
		let a = out.floats(&f, 16);
		skins.push(json!({ "name": models[t].parent.map_or("Armature".to_string(), |p| models[p].name.clone()), "joints": l, "inverseBindMatrices": a }));
	}
	let joints: FxHashSet<usize> = skins.iter().flat_map(|s| s["joints"].as_array().unwrap()).filter_map(|j| j.as_u64()).map(|j| j as usize).collect();
	// the end of a chain only tells how long its last bone is
	let mut drop: FxHashSet<usize> = FxHashSet::default();
	for i in 0..models.len() {
		if let Some(p) = models[i].parent.filter(|p| bones.contains(&i) && !joints.contains(&i) && joints.contains(p)) {
			out.lengths.insert(p, (models[i].t.length()) as f32);
			drop.insert(i);
		}
	}

	// ---- places
	let whole = |i: usize, m: DMat4| -> DMat4 {
		let up = models[i].parent.map_or(head, |p| fix[p].inverse());
		up * m * fix[i]
	};
	let parts = |m: DMat4| -> ([f32; 3], [f32; 4], [f32; 3]) {
		let (mut s, mut r, t) = m.to_scale_rotation_translation();
		if m.determinant() < 0.0 && s.x < 0.0 {
			// a mirror along all three axes says the same as one along x and half a turn; keep what most files mean
			let all = -DVec3::new(-s.x, s.y, s.z);
			let q = DQuat::from_mat3(&(glam::DMat3::from_mat4(m) * glam::DMat3::from_diagonal(1.0 / all)));
			(s, r) = (all, q);
		}
		(t.as_vec3().to_array(), r.normalize().as_quat().to_array(), s.as_vec3().to_array())
	};
	for i in 0..models.len() {
		let (t, r, s) = parts(whole(i, models[i].still()));
		(nodes[i]["translation"], nodes[i]["rotation"], nodes[i]["scale"]) = (json!(t), json!(r), json!(s));
		let extra: serde_json::Map<String, serde_json::Value> = models[i].node.get("Properties70").into_iter().flat_map(|p| p.all("P")).filter(|p| p.props.get(3).and_then(Prop::str).is_some_and(|f| f.contains('U'))).filter_map(|p| {
			let k = p.props.first()?.str()?;
			let v = p.props.get(4)?;
			(!k.is_empty() && k != "currentUVSet").then(|| (k.to_string(), v.str().map_or_else(|| json!(v.f64()), |s| json!(s))))
		}).collect();
		if !extra.is_empty() {
			nodes[i]["extras"] = extra.into();
		}
		if let Some(p) = models[i].parent.filter(|_| !drop.contains(&i)) {
			if nodes[p].get("children").is_none() {
				nodes[p]["children"] = json!([]);
			}
			nodes[p]["children"].as_array_mut().unwrap().push(i.into());
		}
	}
	let roots: Vec<usize> = roots.into_iter().filter(|r| !drop.contains(r)).collect();
	out.json["scenes"] = json!([{ "nodes": roots }]);
	// ---- movement
	if set.animation {
		clips(&s, &models, &at, &nodes, &mut out, fps, &whole, &parts);
	}
	out.json["nodes"] = nodes.into();
	out.json["skins"] = skins.into();
	Ok((read_given(doc, out, set)?, notes))
}
fn matrix(v: &[f64]) -> Option<DMat4> {
	(v.len() == 16).then(|| DMat4::from_cols_slice(v)).filter(|m| m.is_finite() && m.determinant().abs() > 1e-30)
}

type Parts = ([f32; 3], [f32; 4], [f32; 3]);
#[allow(clippy::too_many_arguments)]
fn clips(s: &Scene, models: &[Model], at: &FxHashMap<i64, usize>, nodes: &[serde_json::Value], out: &mut Given, fps: f64, whole: &dyn Fn(usize, DMat4) -> DMat4, parts: &dyn Fn(DMat4) -> Parts) {
	// shape channel -> mesh nodes and the number of the key there
	let mut channel: FxHashMap<i64, Vec<(usize, usize)>> = FxHashMap::default();
	for (i, m) in models.iter().enumerate() {
		for (_, g, _) in s.kids(m.id).filter(|k| k.0.name == "Geometry") {
			let l = s.kids(g).filter(|k| Scene::kind(k.0) == "BlendShape").flat_map(|b| s.kids(b.1)).filter(|k| Scene::kind(k.0) == "BlendShapeChannel");
			for (k, c) in l.enumerate() {
				channel.entry(c.1).or_default().push((i, k));
			}
		}
	}
	let mut stacks: Vec<(&i64, &&Node)> = s.objects.iter().filter(|o| o.1.name == "AnimationStack").collect();
	stacks.sort_by_key(|o| *o.0);
	for (id, stack) in stacks {
		// what moves: model -> translation, rotation, scale by axis
		let mut moves: FxHashMap<usize, [[Option<Curve>; 3]; 3]> = FxHashMap::default();
		let mut keys: FxHashMap<usize, FxHashMap<usize, Curve>> = FxHashMap::default();
		for (_, layer, _) in s.kids(*id).filter(|k| k.0.name == "AnimationLayer") {
			for (_, cn, _) in s.kids(layer).filter(|k| k.0.name == "AnimationCurveNode") {
				for (target, prop) in s.over.get(&cn).into_iter().flatten() {
					let part = match *prop { "Lcl Translation" => 0, "Lcl Rotation" => 1, "Lcl Scaling" => 2, "DeformPercent" => 3, _ => continue };
					for (c, _, axis) in s.kids(cn).filter(|k| k.0.name == "AnimationCurve") {
						let Some(c) = Curve::of(c) else { continue };
						if part == 3 {
							for (i, k) in channel.get(target).into_iter().flatten() {
								if let Some(c) = Curve::of(s.kids(cn).find(|k| k.0.name == "AnimationCurve").unwrap().0) {
									keys.entry(*i).or_default().insert(*k, c);
								}
							}
							continue;
						}
						let Some(i) = at.get(target) else { continue };
						let a = match axis { "d|X" => 0, "d|Y" => 1, "d|Z" => 2, _ => continue };
						moves.entry(*i).or_default()[part][a] = Some(c);
					}
				}
			}
		}
		let all = || moves.values().flatten().flatten().flatten().chain(keys.values().flat_map(|k| k.values()));
		let (Some(first), Some(last)) = (all().filter_map(|c| c.t.first()).min().copied(), all().filter_map(|c| c.t.last()).max().copied()) else { continue };
		let step = TICKS / fps;
		let frames = ((last - first) as f64 / step).round().max(0.0) as usize + 1;
		if frames > 1 << 20 {
			continue;
		}
		let time = |f: usize| first + (f as f64 * step).round() as i64;
		let (mut samplers, mut channels) = (Vec::new(), Vec::new());
		let mut put = |out: &mut Given, node: usize, path: &str, keep: &[usize], v: Vec<f32>, comps: usize| {
			// the first key of a clip is its beginning; an empty lead stays an empty lead
			let lead = (first.max(0) as f64 / TICKS * fps).round();
			let t: Vec<f32> = keep.iter().map(|k| ((*k as f64 + lead) / fps) as f32).collect();
			let (a, b) = (out.floats(&t, 1), out.floats(&v, comps));
			samplers.push(json!({ "input": a, "output": b, "interpolation": "LINEAR" }));
			channels.push(json!({ "sampler": samplers.len() - 1, "target": { "node": node, "path": path } }));
		};
		let mut l: Vec<_> = moves.iter().collect();
		l.sort_by_key(|m| *m.0);
		for (i, c) in l {
			let m = &models[*i];
			let get = |p: usize, or: DVec3, t: i64| DVec3::from_array([0, 1, 2].map(|a| c[p][a].as_ref().map_or(or[a], |c| c.at(t))));
			let mut rows: Vec<Parts> = (0..frames).map(|f| {
				let t = time(f);
				parts(whole(*i, m.local(get(0, m.t, t), get(1, m.r, t), get(2, m.s, t))))
			}).collect();
			for f in 1..frames {
				if Quat::from_array(rows[f].1).dot(Quat::from_array(rows[f - 1].1)) < 0.0 {
					rows[f].1 = rows[f].1.map(|v| -v);
				}
			}
			let still = parts(whole(*i, m.still()));
			let v = |f: usize, p: usize| Vec3::from_array(if p == 0 { rows[f].0 } else { rows[f].2 });
			for (p, name) in [(0, "translation"), (2, "scale")] {
				let size = (0..frames).map(|f| v(f, p).length()).fold(1e-3, f32::max);
				let base = Vec3::from_array(if p == 0 { still.0 } else { still.2 });
				if (0..frames).all(|f| v(f, p).distance(base) <= 1e-5 * size) {
					continue;
				}
				let keep = thin(frames, |k, a, b, t| v(k, p).distance(v(a, p).lerp(v(b, p), t)) <= 1e-4 * size);
				put(out, *i, name, &keep, keep.iter().flat_map(|k| v(*k, p).to_array()).collect(), 3);
			}
			let q = |f: usize| Quat::from_array(rows[f].1);
			let off = |a: Quat, b: Quat| 2.0 * (1.0 - a.dot(b).abs()).max(0.0).sqrt();
			if !(0..frames).all(|f| off(q(f), Quat::from_array(still.1)) <= 1e-4) {
				let keep = thin(frames, |k, a, b, t| q(a).dot(q(b)) > 0.2 && off(q(k), q(a).slerp(q(b), t)) <= 3e-4);
				put(out, *i, "rotation", &keep, keep.iter().flat_map(|k| q(*k).to_array()).collect(), 4);
			}
		}
		for (i, c) in &keys {
			let n = nodes[*i]["mesh"].as_u64().and_then(|m| out.meshes.get(&(m as usize))).map_or(0, |m| m.mesh.shape_keys.len().saturating_sub(1));
			let start: Vec<f32> = nodes[*i]["mesh"].as_u64().and_then(|m| out.meshes.get(&(m as usize))).map_or(vec![], |m| m.mesh.shape_keys.iter().skip(1).map(|k| k.value).collect());
			if n == 0 {
				continue;
			}
			let v: Vec<Vec<f32>> = (0..frames).map(|f| (0..n).map(|k| c.get(&k).map_or(start[k], |c| (c.at(time(f)) / 100.0) as f32)).collect()).collect();
			let keep = thin(frames, |k, a, b, t| (0..n).all(|x| (v[k][x] - (v[a][x] + (v[b][x] - v[a][x]) * t)).abs() < 1e-4));
			put(out, *i, "weights", &keep, keep.iter().flat_map(|k| v[*k].clone()).collect(), 1);
		}
		if !channels.is_empty() {
			let name = clean(stack.props.get(1).and_then(Prop::str).unwrap_or("Animation"));
			let name = name.rsplit('|').next().unwrap_or(&name).to_string();
			out.json["animations"].as_array_mut().unwrap().push(json!({ "name": name, "samplers": samplers, "channels": channels }));
		}
	}
}

fn light(p: &Props, name: &str) -> Light {
	let kind = match p.num("LightType").unwrap_or(0.0) as i32 { 1 => LightKind::Sun, 2 => LightKind::Spot, 3 => LightKind::Area, _ => LightKind::Point };
	let c = p.v3("Color").unwrap_or(DVec3::ONE).as_vec3();
	// 100 is one watt, as other programs read and write it
	let power = p.num("Intensity").unwrap_or(100.0) as f32 / 100.0;
	let mut l = Light { name: name.into(), kind, color: c, power, radius: 0.0, ..Default::default() };
	if kind == LightKind::Spot {
		let outer = p.num("OuterAngle").or(p.num("Cone angle")).unwrap_or(45.0) as f32;
		l.spot_size = outer.to_radians();
		l.spot_blend = 1.0 - (p.num("InnerAngle").unwrap_or(0.0) as f32 / outer.max(1e-3)).clamp(0.0, 1.0);
	}
	if kind == LightKind::Sun {
		l.angle = 0.0;
	}
	l.cast_shadow = p.num("CastShadows").unwrap_or(1.0) != 0.0;
	l
}
fn camera(p: &Props, name: &str, unit: f32) -> Camera {
	let f = |k: &str, or: f64| p.num(k).unwrap_or(or) as f32;
	let mut c = Camera { name: name.into(), ..Default::default() };
	let (w, h) = (f("FilmWidth", 0.816) * 25.4, f("FilmHeight", 0.612) * 25.4);
	(c.sensor_width, c.sensor_height) = (w, h);
	c.lens = p.num("FocalLength").map_or_else(|| w * 0.5 / (f("FieldOfView", 40.0) * 0.5).to_radians().tan().max(1e-4), |v| v as f32);
	if w > 0.0 && h > 0.0 {
		c.shift = Vec2::new(f("FilmOffsetX", 0.0) * 25.4 / w, f("FilmOffsetY", 0.0) * 25.4 / w);
	}
	if p.num("CameraProjectionType").unwrap_or(0.0) as i32 == 1 {
		c.kind = CameraKind::Orthographic;
		c.ortho_scale = f("OrthoZoom", 1.0);
	}
	(c.clip_start, c.clip_end) = ((f("NearPlane", 10.0) * unit).max(1e-6), (f("FarPlane", 10000.0) * unit).max(1e-3));
	c
}

fn surface(doc: &mut Document, s: &Scene, n: &Node, id: i64, pictures: &mut FxHashMap<(i64, bool), Option<Id<Image>>>, notes: &mut Vec<String>) -> Look {
	let p = s.props(n);
	let find = |k: &[&str]| k.iter().find_map(|k| p.num(k));
	let col = |k: &[&str]| k.iter().find_map(|k| p.v3(k)).map(|v| v.as_vec3());
	let mut l = Look { name: clean(n.props.get(1).and_then(Prop::str).unwrap_or("Material")), ..Default::default() };
	let base = col(&["Maya|base_color", "Maya|baseColor", "3dsMax|Parameters|base_color", "DiffuseColor", "Diffuse"]).unwrap_or(Vec3::splat(0.8)) * if p.0.contains_key("Maya|base_color") { 1.0 } else { p.num("DiffuseFactor").unwrap_or(1.0) as f32 };
	let clear = match (p.num("TransparencyFactor"), p.v3("TransparentColor")) {
		(Some(f), Some(c)) => (f * c.element_sum() / 3.0) as f32,
		(Some(f), None) => f as f32,
		_ => 0.0,
	};
	// some write the opacity itself, and some a transparency of 1 for solid things
	let alpha = p.num("Opacity").map_or(1.0 - clear, |v| v as f32);
	l.base = base.extend(if alpha <= 0.0 && p.num("Opacity").is_none() { 1.0 } else { alpha.clamp(0.0, 1.0) });
	l.metallic = find(&["Maya|metallic", "Maya|metalness", "3dsMax|Parameters|metalness", "ReflectionFactor"]).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
	l.roughness = find(&["Maya|roughness", "Maya|specularRoughness", "3dsMax|Parameters|roughness"]).map_or_else(|| 1.0 - (find(&["Shininess", "ShininessExponent"]).unwrap_or(20.0).max(0.0).sqrt() / 10.0).min(1.0) as f32, |v| v as f32);
	l.specular = (p.num("SpecularFactor").unwrap_or(0.25) as f32 * 2.0).min(1.0);
	l.emission = col(&["Maya|emissive", "EmissiveColor", "Emissive"]).unwrap_or(Vec3::ZERO);
	l.emission_strength = find(&["Maya|emissive_intensity", "EmissiveFactor"]).unwrap_or(1.0) as f32;
	if l.emission_strength == 0.0 {
		l.emission = Vec3::ZERO;
	}
	l.normal_strength = p.num("BumpFactor").unwrap_or(1.0) as f32;
	for (t, tid, prop) in s.kids(id).filter(|k| k.0.name == "Texture") {
		let k = prop.to_lowercase();
		let any = |w: &[&str]| w.iter().any(|w| k.contains(w));
		let (input, channel): (&'static str, &'static str) = if any(&["normal"]) {
			("Normal", "")
		} else if any(&["emissive", "emission"]) {
			("Emission Color", "")
		} else if any(&["metal", "reflectionfactor"]) {
			("Metallic", "r")
		} else if any(&["rough", "shininess"]) {
			("Roughness", "r")
		} else if any(&["transparen", "opacity"]) {
			("Alpha", "a")
		} else if any(&["diffuse", "color_map", "basecolor", "base_color"]) {
			("Base Color", "")
		} else if any(&["bump"]) {
			("Normal", "")
		} else {
			continue;
		};
		let color = matches!(input, "Base Color" | "Emission Color");
		let made = *pictures.entry((tid, color)).or_insert_with(|| match picture(doc, s, t, tid, color) {
			Ok(i) => Some(i),
			Err(e) => {
				notes.push(format!("{e:#}"));
				None
			}
		});
		let Some(i) = made else { continue };
		let tp = s.props(t);
		let mut m = Map::new(input, i, channel);
		let two = |k: &str, or: f64| tp.v3(k).map_or(Vec2::splat(or as f32), |v| Vec2::new(v.x as f32, v.y as f32));
		(m.offset, m.scale) = (two("Translation", 0.0), two("Scaling", 1.0));
		m.rotation = tp.v3("Rotation").map_or(0.0, |r| r.z.to_radians() as f32);
		if tp.num("WrapModeU").unwrap_or(0.0) as i32 == 1 {
			m.extension = "extend";
		}
		if let Some(u) = tp.text("UVSet").filter(|u| !u.is_empty() && *u != "default") {
			m.uv = u.to_string();
		}
		if input == "Emission Color" && l.emission == Vec3::ZERO {
			(l.emission, l.emission_strength) = (Vec3::ONE, 1.0);
		}
		if !l.maps.iter().any(|x| x.input == input) {
			l.maps.push(m);
		}
	}
	l.blend = l.base.w < 1.0 || l.maps.iter().any(|m| m.input == "Alpha");
	l
}
fn picture(doc: &mut Document, s: &Scene, t: &Node, id: i64, color: bool) -> Result<Id<Image>> {
	let space = if color { ColorSpace::Srgb } else { ColorSpace::Data };
	let video = s.kids(id).find(|k| k.0.name == "Video").map(|k| k.0);
	let name = clean(video.unwrap_or(t).props.get(1).and_then(Prop::str).unwrap_or("Image"));
	let names: Vec<String> = [Some(t), video].into_iter().flatten().flat_map(|n| ["RelativeFilename", "FileName", "Filename"].map(|k| n.text(k).replace('\\', "/"))).filter(|n| !n.is_empty()).collect();
	if let Some(Prop::Raw(b)) = video.and_then(|v| v.value("Content")).filter(|b| matches!(b, Prop::Raw(b) if !b.is_empty())) {
		let file = names.first().map(|n| crate::common::stem(Path::new(n))).unwrap_or(name);
		return crate::common::image(doc, &file, b, "", space);
	}
	// as written, beside the file, and in the folders where exporters put them
	let mut l: Vec<PathBuf> = Vec::new();
	for n in &names {
		let p = Path::new(n);
		let file = p.file_name().unwrap_or_default();
		l.extend([s.dir.join(p), s.dir.join(file), s.dir.join("textures").join(file), s.dir.join("Textures").join(file), s.dir.join("..").join("textures").join(file)]);
	}
	let p = l.iter().find(|p| p.is_file()).with_context(|| format!("picture '{}' was not found", names.first().unwrap_or(&name)))?;
	crate::common::image_file(doc, p, space)
}

/// A value per corner of a layer element, whatever it was stored for.
fn layer(n: &Node, values: &str, index: &str, comps: usize, corners: &[u32], face_of: &[u32]) -> Option<Vec<[f32; 4]>> {
	let v = n.doubles(values);
	let i = n.ints(index);
	let (map, how) = (n.text("MappingInformationType"), n.text("ReferenceInformationType"));
	let count = v.len() / comps;
	if count == 0 {
		return None;
	}
	Some(
		(0..corners.len())
			.map(|c| {
				let k = match map {
					"ByPolygonVertex" => c,
					"ByVertex" | "ByVertice" => corners[c] as usize,
					"ByPolygon" => face_of[c] as usize,
					_ => 0,
				};
				let k = if how == "Direct" || i.is_empty() { k } else { i.get(k).copied().filter(|k| *k >= 0).unwrap_or(0) as usize };
				let mut o = [0.0, 0.0, 0.0, 1.0];
				if k < count {
					(0..comps).for_each(|a| o[a] = v[k * comps + a] as f32);
				}
				o
			})
			.collect(),
	)
}
fn mesh(n: &Node, name: &str, s: &Scene, deform: &[(&Node, i64)]) -> Result<Option<Ready>> {
	let pos: Vec<Vec3> = n.doubles("Vertices").as_chunks::<3>().0.iter().map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)).collect();
	let ind = n.ints("PolygonVertexIndex");
	if pos.is_empty() {
		return Ok(None);
	}
	let (mut faces, mut face): (Vec<Vec<u32>>, Vec<u32>) = Default::default();
	let (mut corners, mut face_of) = (Vec::with_capacity(ind.len()), Vec::with_capacity(ind.len()));
	for i in &ind {
		let v = if *i < 0 { !*i } else { *i };
		ensure!((v as usize) < pos.len(), "a face points to a vertex that is not there");
		face.push(v as u32);
		corners.push(v as u32);
		face_of.push(faces.len() as u32);
		if *i < 0 {
			faces.push(std::mem::take(&mut face));
		}
	}
	corners.truncate(corners.len() - face.len());
	face_of.truncate(corners.len());
	// faces with fewer than three different corners are lines or nothing
	let good: Vec<bool> = faces.iter().map(|f| f.len() > 2 && (0..f.len()).all(|k| f[k] != f[(k + 1) % f.len()])).collect();
	let lines: Vec<[u32; 2]> = faces.iter().filter(|f| f.len() == 2 && f[0] != f[1]).map(|f| [f[0], f[1]]).collect();
	let kept: Vec<&Vec<u32>> = faces.iter().zip(&good).filter(|f| *f.1).map(|f| f.0).collect();
	let mut m = Mesh::from_faces(name, pos.clone(), &kept);
	if !lines.is_empty() {
		m.rebuild_edges(&lines);
	}
	let keep: Vec<usize> = (0..corners.len()).filter(|c| good[face_of[*c] as usize]).collect();
	let pick = |l: Vec<[f32; 4]>| -> Vec<[f32; 4]> { keep.iter().map(|c| l[*c]).collect() };
	for (k, u) in n.all("LayerElementUV").enumerate() {
		let Some(l) = layer(u, "UV", "UVIndex", 2, &corners, &face_of) else { continue };
		let given = u.text("Name");
		let name = if given.is_empty() || m.attrs.contains_key(given) { uv_name(k) } else { given.to_string() };
		m.set_attr(&name, Domain::Corner, AttrData::Vec2(pick(l).iter().map(|v| Vec2::new(v[0], v[1])).collect::<Vec<_>>().into()));
		if m.active_uv.is_empty() || k == 0 {
			m.active_uv = name;
		}
	}
	for (k, c) in n.all("LayerElementColor").enumerate() {
		let Some(l) = layer(c, "Colors", "ColorIndex", 4, &corners, &face_of) else { continue };
		let given = c.text("Name");
		let name = if k == 0 && (given.is_empty() || given == "colorSet1") { attr::COLOR.to_string() } else if given.is_empty() { format!("{}.{k:03}", attr::COLOR) } else { given.to_string() };
		m.set_attr(&name, Domain::Corner, AttrData::Vec4(pick(l).into_iter().map(Vec4::from_array).collect::<Vec<_>>().into()));
		if k == 0 {
			m.active_color = name;
		}
	}
	if let Some(l) = n.get("LayerElementMaterial").filter(|l| l.text("MappingInformationType") == "ByPolygon") {
		let v = l.ints("Materials");
		let v: Vec<i32> = (0..faces.len()).filter(|f| good[*f]).map(|f| v.get(f).copied().unwrap_or(0).max(0) as i32).collect();
		if v.iter().any(|v| *v != 0) {
			m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(v.into()));
		}
	}
	// ---- edges are named by the corner they start from
	let ends = |c: usize| -> Option<[u32; 2]> {
		let a = *corners.get(c)?;
		let f = face_of[c];
		let b = if face_of.get(c + 1) == Some(&f) { corners[c + 1] } else { corners[(0..=c).rev().take_while(|k| face_of[*k] == f).last()?] };
		Some(if a < b { [a, b] } else { [b, a] })
	};
	let named: Vec<Option<[u32; 2]>> = n.ints("Edges").iter().map(|c| ends(*c as usize)).collect();
	let by_edge = |m: &mut Mesh, l: &Node, values: &str, target: &str, f: &dyn Fn(f64) -> f32, flag: bool| {
		let v = l.doubles(values);
		if l.text("MappingInformationType") != "ByEdge" || v.len() != named.len() || v.is_empty() {
			return;
		}
		let table: FxHashMap<[u32; 2], f32> = named.iter().zip(&v).filter_map(|(e, v)| Some(((*e)?, f(*v)))).filter(|x| x.1 > 0.0).collect();
		if table.is_empty() {
			return;
		}
		let l: Vec<f32> = m.edges.iter().map(|e| table.get(&if e[0] < e[1] { [e[0], e[1]] } else { [e[1], e[0]] }).copied().unwrap_or(0.0)).collect();
		m.set_attr(target, Domain::Edge, if flag { AttrData::Bool(l.iter().map(|v| (*v > 0.0) as u8).collect::<Vec<_>>().into()) } else { AttrData::F32(l.into()) });
	};
	if let Some(l) = n.get("LayerElementEdgeCrease") {
		by_edge(&mut m, l, "EdgeCrease", attr::CREASE, &|v| v.clamp(0.0, 1.0) as f32, false);
	}
	let normals = n.get("LayerElementNormal").and_then(|l| layer(l, "Normals", "NormalsIndex", 3, &corners, &face_of)).map(|l| pick(l).iter().map(|v| Vec3::new(v[0], v[1], v[2]).normalize_or_zero()).collect::<Vec<_>>());
	if let Some(l) = n.get("LayerElementSmoothing").filter(|_| normals.is_none()) {
		by_edge(&mut m, l, "Smoothing", attr::SHARP_EDGE, &|v| (v == 0.0) as u8 as f32, true);
		if l.text("MappingInformationType") == "ByPolygon" {
			// smoothing groups: hard where two faces share none
			let g = l.ints("Smoothing");
			let g: Vec<i64> = (0..faces.len()).filter(|f| good[*f]).map(|f| g.get(f).copied().unwrap_or(0)).collect();
			let mut at: FxHashMap<[u32; 2], (i64, bool)> = FxHashMap::default();
			for f in 0..m.faces() {
				let v = m.face_verts(f);
				for k in 0..v.len() {
					let (a, b) = (v[k], v[(k + 1) % v.len()]);
					at.entry([a.min(b), a.max(b)]).and_modify(|e| e.1 |= e.0 & g[f] == 0).or_insert((g[f], false));
				}
			}
			let l: Vec<u8> = m.edges.iter().map(|e| at.get(&[e[0].min(e[1]), e[0].max(e[1])]).is_some_and(|x| x.1) as u8).collect();
			m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool(l.into()));
		}
	}
	// ---- shapes
	let blends: Vec<(&Node, i64)> = deform.iter().filter(|d| Scene::kind(d.0) == "BlendShape").flat_map(|d| s.kids(d.1)).filter(|k| Scene::kind(k.0) == "BlendShapeChannel").map(|k| (k.0, k.1)).collect();
	if !blends.is_empty() {
		m.shape_keys.push(ShapeKey { name: "Basis".into(), positions: pos.clone().into(), slider_max: 1.0, ..Default::default() });
		for (c, id) in blends {
			let mut p = pos.clone();
			// several shapes in one channel are steps on the way; the last one is where it ends
			if let Some((g, _, _)) = s.kids(id).filter(|k| k.0.name == "Geometry").last() {
				for (i, d) in g.ints("Indexes").iter().zip(g.doubles("Vertices").as_chunks::<3>().0.iter()) {
					if let Some(p) = p.get_mut(*i as usize) {
						*p += Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32);
					}
				}
			}
			let name = clean(c.props.get(1).and_then(Prop::str).unwrap_or("Key"));
			let name = name.rsplit('.').next().unwrap_or(&name).to_string();
			let v = c.value("DeformPercent").and_then(Prop::f64).unwrap_or(0.0) / 100.0;
			m.shape_keys.push(ShapeKey { name, value: v as f32, positions: p.into(), slider_max: 1.0, ..Default::default() });
		}
	}
	Ok(Some(Ready { mesh: m, normals, weights: vec![] }))
}
fn warp(r: &mut Ready, x: Mat4) {
	r.mesh.positions.make_mut().iter_mut().for_each(|p| *p = x.transform_point3(*p));
	r.mesh.shape_keys.iter_mut().for_each(|k| k.positions.make_mut().iter_mut().for_each(|p| *p = x.transform_point3(*p)));
	let turn = Mat3::from_mat4(x).inverse().transpose();
	r.normals.iter_mut().flatten().for_each(|n| *n = (turn * *n).normalize_or_zero());
}
