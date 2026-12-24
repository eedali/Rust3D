//! The scene of every frame, baked.
use super::ogawa::{Branch, FREE, Node, Pen, Pod, Times, Track};
use crate::common::Space;
use crate::gltf_out::{Report, Settings};
use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec2, Vec3};
use r3d_core::{Camera, DataKind, Document, Id, Material, Mesh, Object, Value, attr};
use r3d_eval::{EvalScene, Evaluator, Instance, Options};
use rustc_hash::{FxHashMap, FxHashSet};
use std::io::{BufWriter, Seek, Write};
use std::path::Path;

const POINTS: &str = "geoScope=vtx;interpretation=point";
fn param(scope: &str, what: &str, n: usize, name: &str) -> String {
	let name = if name.is_empty() { String::new() } else { format!(";sourceName={}", name.replace([';', '='], "_")) };
	format!("arrayExtent=1;geoScope={scope};interpretation={what};isGeomParam=true;podExtent={n};podName=float32_t{name}")
}
fn schema(kind: &str, holder: &str, geom: bool) -> (String, String) {
	let base = if geom { ";schemaBaseType=AbcGeom_GeomBase_v1" } else { "" };
	(format!("schema=AbcGeom_{kind}{base};schemaObjTitle=AbcGeom_{kind}:{holder}"), format!("schema=AbcGeom_{kind}{base}"))
}

/// Something with a place: an object, or a copy that hangs on one.
struct Item {
	object: Id<Object>,
	up: Option<usize>,
	name: String,
	place: Track,
	shown: Track,
	shape: Option<Shape>,
	lens: Option<Track>,
	extras: Vec<Branch>,
	seen: bool,
}
struct Shape {
	name: String,
	/// mesh of the last frame
	key: u64,
	at: Track,
	index: Track,
	counts: Track,
	bounds: Track,
	normals: Track,
	uvs: Vec<(String, Track)>,
	colors: Vec<(String, Track)>,
	parts: Vec<(String, Track)>,
}
impl Shape {
	fn tracks(&mut self) -> impl Iterator<Item = &mut Track> {
		[&mut self.at, &mut self.index, &mut self.counts, &mut self.bounds, &mut self.normals].into_iter().chain(self.uvs.iter_mut().chain(&mut self.colors).map(|t| &mut t.1))
	}
}

pub fn write(doc: &Document, path: &Path, set: &Settings) -> Result<Report> {
	let sc = doc.active_scene();
	let frames: Vec<i32> = if set.animation { (sc.frame_start..=sc.frame_end.max(sc.frame_start)).collect() } else { vec![sc.frame.round() as i32] };
	let sp = Space { y_up: true, scale: 1.0 / ((sc.unit_scale as f32).max(1e-9) * set.scale.max(1e-9)) };
	let list: Vec<Id<Object>> = r3d_eval::visible_objects(doc, true).into_iter().map(|x| x.0).filter(|i| doc.objects.get(*i).is_some_and(|o| (!set.take.selected || o.selected) && (o.data.is_none_or(|d| d.kind != DataKind::Light)) && (set.cameras || o.data.is_none_or(|d| d.kind != DataKind::Camera)))).collect();
	ensure!(!list.is_empty(), "{}", if set.take.selected { "nothing is selected" } else { "the scene is empty" });
	if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
		std::fs::create_dir_all(d)?;
	}
	// a long shot is written while it is worked out; the name is only taken when it is whole
	let part = path.with_extension("abc.part");
	let file = std::fs::File::create(&part).with_context(|| part.display().to_string())?;
	let r = bake(doc, set, &sp, &list, &frames, BufWriter::with_capacity(1 << 20, file));
	match r {
		Ok(r) => {
			std::fs::rename(&part, path).with_context(|| path.display().to_string())?;
			Ok(r)
		}
		Err(e) => {
			let _ = std::fs::remove_file(&part);
			Err(e)
		}
	}
}

fn bake<W: Write + Seek>(doc: &Document, set: &Settings, sp: &Space, list: &[Id<Object>], frames: &[i32], w: W) -> Result<Report> {
	let sc = doc.active_scene();
	let times = vec![Times { cycle: 1.0, stored: vec![0.0] }, if frames.len() > 1 { Times { cycle: 1.0 / sc.fps, stored: vec![frames[0] as f64 / sc.fps] } } else { Times { cycle: FREE, stored: vec![frames[0] as f64 / sc.fps] } }];
	let mut pen = Pen::new(w, times)?;
	let within: FxHashSet<Id<Object>> = list.iter().copied().collect();
	let mut order = list.to_vec();
	let above = |i: Id<Object>| std::iter::successors(doc.objects.get(i).map(|o| o.parent), |p| doc.objects.get(*p).map(|o| o.parent)).take_while(|p| *p != Id::NONE);
	order.sort_by_key(|i| above(*i).count());
	let mut bare = doc.clone();
	if !set.take.modifiers {
		for i in list {
			bare.objects.get_mut(*i).unwrap().modifiers.clear();
		}
	}
	let mut b = Bake { sp: *sp, items: vec![], at: Default::default(), copies: Default::default(), names: Default::default(), report: Report::default(), aspect: sc.render.width as f32 / sc.render.height.max(1) as f32 };
	for i in order {
		let up = above(i).find(|p| within.contains(p)).map(|p| b.at[&p]);
		let x = doc.objects.get(i).unwrap();
		let n = b.item(i, &x.name, up);
		b.at.insert(i, n);
		b.items[n].extras = extras(&mut pen, x)?;
	}
	let ev = Evaluator::new();
	for (k, f) in frames.iter().enumerate() {
		let s = ev.scene(&bare, &Options { time: *f as f64, render: true, aspect: b.aspect, camera: Id::NONE });
		b.frame(&mut pen, &s, k)?;
	}
	b.finish(pen, frames, sc.fps)
}
fn extras<W: Write + Seek>(pen: &mut Pen<W>, x: &Object) -> Result<Vec<Branch>> {
	let mut l = Vec::new();
	for (k, v) in x.props.iter() {
		let (pod, n, b) = match v {
			Value::Bool(v) => (Pod::Bool, 1, vec![*v as u8]),
			Value::Int(v) => (Pod::I32, 1, (*v as i32).to_le_bytes().to_vec()),
			Value::Float(v) => (Pod::F64, 1, v.to_le_bytes().to_vec()),
			Value::Vec3(v) => (Pod::F32, 3, bytemuck::cast_slice(&v.to_array()).to_vec()),
			Value::Str(v) => (Pod::Text, 1, format!("{v}\0").into_bytes()),
			_ => continue,
		};
		let mut t = Track::new(&k.replace('/', "_"), "", false, pod, n, 0);
		pen.put(&mut t, &b)?;
		l.push(Branch::Track(t));
	}
	Ok(l)
}

struct Bake {
	sp: Space,
	items: Vec<Item>,
	at: FxHashMap<Id<Object>, usize>,
	/// object that placed it, object that is shown, number of the copy
	copies: FxHashMap<(Id<Object>, Id<Object>, u64), usize>,
	/// names below one parent
	names: FxHashMap<Option<usize>, FxHashSet<String>>,
	report: Report,
	aspect: f32,
}
fn bytes<T: bytemuck::NoUninit>(l: &[T]) -> &[u8] {
	bytemuck::cast_slice(l)
}
impl Bake {
	fn name(&mut self, up: Option<usize>, name: &str) -> String {
		// a slash would be another level
		let base = if name.is_empty() { "Object".into() } else { name.replace('/', "_") };
		let l = self.names.entry(up).or_default();
		let n = std::iter::once(base.clone()).chain((1..).map(|k| format!("{base}_{k}"))).find(|n| !l.contains(n)).unwrap();
		l.insert(n.clone());
		n
	}
	fn item(&mut self, object: Id<Object>, name: &str, up: Option<usize>) -> usize {
		let name = self.name(up, name);
		self.items.push(Item { object, up, name, place: Track::new(".vals", "", false, Pod::F64, 16, 1), shown: Track::new("visible", "", false, Pod::I8, 1, 1), shape: None, lens: None, extras: vec![], seen: false });
		self.items.len() - 1
	}
	fn frame<W: Write + Seek>(&mut self, pen: &mut Pen<W>, s: &EvalScene, k: usize) -> Result<()> {
		self.items.iter_mut().for_each(|i| i.seen = false);
		let turn = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2);
		let c = self.sp.basis();
		let back = c.inverse();
		// ---- places
		let of = |b: &Self, i: usize| {
			let x = b.items[i].object;
			let m = s.world.matrix(x);
			if s.doc.objects.get(x).is_some_and(|x| x.data.is_some_and(|d| d.kind == DataKind::Camera)) { m * turn } else { m }
		};
		let places: Vec<Mat4> = (0..self.items.len()).map(|i| of(self, i)).collect();
		let base: Vec<(Id<Object>, usize)> = self.at.iter().map(|x| (*x.0, *x.1)).collect();
		for (_, i) in &base {
			let m = self.items[*i].up.map_or(Mat4::IDENTITY, |u| places[u].inverse()) * places[*i];
			let it = &mut self.items[*i];
			pen.put(&mut it.place, bytes(&(back * m * c).as_dmat4().to_cols_array()))?;
			// hidden while it moves
			let hide = s.doc.objects.get(it.object).is_none_or(|o| o.hide_render);
			pen.put(&mut it.shown, bytes(&[!hide as i8]))?;
			it.seen = true;
			// ---- cameras
			let Some(l) = s.doc.objects.get(it.object).and_then(|o| o.data_id::<Camera>()).and_then(|c| s.doc.cameras.get(c)) else { continue };
			let u = self.sp.scale;
			let v: [f64; 16] = [l.lens, l.sensor_width * 0.1, l.shift.x * l.sensor_width * 0.1, l.sensor_width * 0.1 / self.aspect, l.shift.y * l.sensor_width * 0.1, 1.0, 0.0, 0.0, 0.0, 0.0, if l.dof.enabled { l.dof.fstop } else { 0.0 }, l.dof.distance / u, 0.0, 0.0, l.clip_start / u, l.clip_end / u].map(|v| v as f64);
			let t = it.lens.get_or_insert_with(|| Track::new(".core", "", false, Pod::F64, 16, 1));
			pen.put(t, bytes(&v))?;
		}
		// ---- shapes
		let mut own: FxHashSet<usize> = FxHashSet::default();
		for i in s.instances.iter().filter(|i| i.volume.is_none() && !i.mesh.src.corner_verts.is_empty()) {
			let Some(&root) = self.at.get(&i.root) else { continue };
			let n = if i.object == i.root && i.copy == 0 && own.insert(root) { root } else {
				let key = (i.root, i.object, i.copy);
				let n = match self.copies.get(&key) {
					Some(n) if self.items[*n].seen => continue,
					Some(n) => *n,
					None => {
						let name = s.doc.objects.get(i.object).map_or("Copy".to_string(), |o| o.name.clone());
						let n = self.item(i.object, &format!("{name}_{}", i.copy), Some(root));
						self.copies.insert(key, n);
						n
					}
				};
				let it = &mut self.items[n];
				let m = bytes(&(back * (places[root].inverse() * i.matrix) * c).as_dmat4().to_cols_array()).to_vec();
				late(pen, &mut it.place, &m, k)?;
				if it.shown.len() == 0 && k > 0 {
					late(pen, &mut it.shown, &[0], k - 1)?;
				}
				pen.put(&mut it.shown, &[1])?;
				it.seen = true;
				n
			};
			self.shape(pen, s, n, i, k)?;
		}
		// ---- what is not there in this frame
		for it in self.items.iter_mut().filter(|i| !i.seen) {
			pen.put(&mut it.shown, &[0])?;
			it.place.hold();
		}
		for sh in self.items.iter_mut().filter_map(|i| i.shape.as_mut()) {
			sh.tracks().for_each(|t| t.hold_to(k + 1));
		}
		Ok(())
	}
	fn shape<W: Write + Seek>(&mut self, pen: &mut Pen<W>, s: &EvalScene, n: usize, i: &Instance, k: usize) -> Result<()> {
		let doc = &s.doc;
		if self.items[n].shape.as_ref().is_some_and(|x| x.key == i.mesh.key) {
			return Ok(());
		}
		let m: Mesh = i.mesh.whole().into_owned();
		if self.items[n].shape.is_none() {
			let name = doc.objects.get(i.object).and_then(|o| o.data).and_then(|d| doc.name_of(d)).unwrap_or("Shape").replace('/', "_");
			let mut uvs = m.uv_names();
			if let Some(k) = uvs.iter().position(|n| *n == m.active_uv) {
				uvs[..=k].rotate_right(1);
			}
			let uvs = uvs.iter().enumerate().map(|(k, u)| (u.to_string(), Track::new(if k == 0 { "uv" } else { u }, &param("fvr", "vector", 2, u), true, Pod::F32, 2, 1))).collect();
			let colors = m.attrs.iter().filter(|(n, _)| **n == *attr::COLOR || *n == &m.active_color).map(|(n, _)| (n.to_string(), Track::new(n, &param("fvr", "rgba", 4, n), true, Pod::F32, 4, 1))).collect();
			let new = |name: &str, meta: &str, array, pod, extent| Track::new(name, meta, array, pod, extent, 1);
			self.items[n].shape = Some(Shape {
				name,
				key: 0,
				at: new("P", POINTS, true, Pod::F32, 3),
				index: new(".faceIndices", "", true, Pod::I32, 1),
				counts: new(".faceCounts", "", true, Pod::I32, 1),
				bounds: new(".selfBnds", "interpretation=box", false, Pod::F64, 6),
				normals: new("N", &param("fvr", "normal", 3, ""), true, Pod::F32, 3),
				uvs,
				colors,
				parts: self.parts(pen, doc, &m, &i.materials)?,
			});
			self.report.triangles += i.mesh.indices.len();
		}
		let sp = self.sp;
		let sh = self.items[n].shape.as_mut().unwrap();
		sh.key = i.mesh.key;
		// faces go round the other way in this format
		let back: Vec<u32> = (0..m.faces()).flat_map(|f| m.face_range(f).rev()).map(|c| c as u32).collect();
		let pts: Vec<Vec3> = m.positions.iter().map(|p| sp.to_file(*p)).collect();
		let (lo, hi) = pts.iter().fold((Vec3::MAX, Vec3::MIN), |a, p| (a.0.min(*p), a.1.max(*p)));
		late(pen, &mut sh.at, bytes(&pts), k)?;
		late(pen, &mut sh.bounds, bytes(&[lo.as_dvec3().to_array(), hi.as_dvec3().to_array()].concat()), k)?;
		late(pen, &mut sh.index, bytes(&back.iter().map(|c| m.corner_verts[*c as usize]).collect::<Vec<u32>>()), k)?;
		late(pen, &mut sh.counts, bytes(&(0..m.faces()).map(|f| m.face_range(f).len() as u32).collect::<Vec<_>>()), k)?;
		let normals = r3d_geom::normals::corner_normals(&m).unwrap_or_else(|| (0..m.faces()).flat_map(|f| std::iter::repeat_n(m.face_normal(f), m.face_range(f).len())).collect());
		late(pen, &mut sh.normals, bytes(&back.iter().map(|c| sp.back(normals[*c as usize])).collect::<Vec<_>>()), k)?;
		for (name, t) in &mut sh.uvs {
			if let Some(u) = m.vec2s(name).filter(|u| u.len() == m.corners()) {
				late(pen, t, bytes(&back.iter().map(|c| u[*c as usize]).collect::<Vec<Vec2>>()), k)?;
			}
		}
		for (name, t) in &mut sh.colors {
			let Some(a) = m.attrs.get(name) else { continue };
			let at = |c: u32| match a.domain {
				r3d_core::Domain::Corner => c as usize,
				_ => m.corner_verts[c as usize] as usize,
			};
			late(pen, t, bytes(&back.iter().map(|c| a.data.get4(at(*c))).collect::<Vec<_>>()), k)?;
		}
		Ok(())
	}
	/// Faces by material, named as the materials are.
	fn parts<W: Write + Seek>(&self, pen: &mut Pen<W>, doc: &Document, m: &Mesh, l: &[Option<Id<Material>>]) -> Result<Vec<(String, Track)>> {
		let slot = m.ints(attr::MATERIAL);
		let mut by: Vec<(String, Vec<i32>)> = Vec::new();
		for f in 0..m.faces() {
			let s = slot.map_or(0, |s| s[f].max(0) as usize);
			let Some(x) = l.get(s).copied().flatten().and_then(|m| doc.materials.get(m)) else { continue };
			let name = x.name.replace('/', "_");
			match by.iter_mut().find(|b| b.0 == name) {
				Some(b) => b.1.push(f as i32),
				None => by.push((name, vec![f as i32])),
			}
		}
		by.into_iter().map(|(n, f)| {
			let mut t = Track::new(".faces", "", true, Pod::I32, 1, 0);
			pen.put(&mut t, bytes(&f))?;
			Ok((n, t))
		}).collect()
	}
	fn finish<W: Write + Seek>(mut self, mut pen: Pen<W>, frames: &[i32], fps: f64) -> Result<Report> {
		let mut kids: Vec<Vec<usize>> = vec![vec![]; self.items.len()];
		let mut tops = Vec::new();
		for (k, i) in self.items.iter().enumerate() {
			match i.up {
				Some(u) => kids[u].push(k),
				None => tops.push(k),
			}
		}
		self.report.nodes = self.items.len();
		self.report.animations = (frames.len() > 1) as usize;
		let mut items: Vec<Option<Item>> = self.items.drain(..).map(Some).collect();
		let mut l = Vec::new();
		for t in tops {
			l.push(node(&mut pen, &mut items, &kids, t)?);
		}
		let about = format!("FramesPerTimeUnit={fps:.6};_ai_AlembicVersion=Alembic 1.8.5;_ai_Application={} {}", r3d_core::APP_NAME, r3d_core::VERSION);
		pen.close(Node { name: String::new(), meta: String::new(), props: vec![], kids: l }, &about)?;
		Ok(self.report)
	}
}
/// A sample of something that may only have appeared now: until now it was as it is.
fn late<W: Write + Seek>(pen: &mut Pen<W>, t: &mut Track, b: &[u8], k: usize) -> Result<()> {
	let new = t.len() == 0;
	t.hold_to(k);
	pen.put(t, b)?;
	if new {
		t.hold_to(k + 1);
	}
	Ok(())
}
fn node<W: Write + Seek>(pen: &mut Pen<W>, items: &mut [Option<Item>], kids: &[Vec<usize>], i: usize) -> Result<Node> {
	let it = items[i].take().context("an object hangs on itself")?;
	let one = |pen: &mut Pen<W>, name: &str, pod, times, v: &[u8]| -> Result<Branch> {
		let mut t = Track::new(name, "", false, pod, 1, times);
		pen.put(&mut t, v)?;
		Ok(Branch::Track(t))
	};
	let (title, inner) = schema("Xform_v3", ".xform", false);
	let mut l = vec![one(pen, ".inherits", Pod::Bool, 1, &[1])?, one(pen, ".ops", Pod::U8, 0, &[0x30])?, Branch::Track(it.place), one(pen, "isNotConstantIdentity", Pod::Bool, 0, &[1])?];
	if !it.extras.is_empty() {
		l.push(Branch::Compound { name: ".userProperties".into(), meta: String::new(), kids: it.extras });
	}
	let mut n = Node { name: it.name, meta: title, props: vec![Branch::Compound { name: ".xform".into(), meta: inner, kids: l }, Branch::Track(it.shown)], kids: vec![] };
	if let Some(s) = it.shape {
		let (title, inner) = schema("PolyMesh_v1", ".geom", true);
		let mut l: Vec<Branch> = [s.bounds, s.at, s.index, s.counts].into_iter().map(Branch::Track).collect();
		let mut more: Vec<Branch> = Vec::new();
		for (k, (_, t)) in s.uvs.into_iter().enumerate().filter(|t| t.1.1.len() > 0) {
			if k == 0 { l.push(Branch::Track(t)) } else { more.push(Branch::Track(t)) }
		}
		more.extend(s.colors.into_iter().filter(|t| t.1.len() > 0).map(|t| Branch::Track(t.1)));
		l.push(Branch::Track(s.normals));
		if !more.is_empty() {
			l.push(Branch::Compound { name: ".arbGeomParams".into(), meta: String::new(), kids: more });
		}
		let mut names = FxHashSet::default();
		let parts = s.parts.into_iter().filter(|p| names.insert(p.0.clone())).map(|(name, t)| {
			let (title, inner) = schema("FaceSet_v1", ".faceset", true);
			let mut b = Track::new(".selfBnds", "interpretation=box", false, Pod::F64, 6, 0);
			pen.put(&mut b, bytes(&[f64::MAX, f64::MAX, f64::MAX, -f64::MAX, -f64::MAX, -f64::MAX]))?;
			Ok(Node { name, meta: title, props: vec![Branch::Compound { name: ".faceset".into(), meta: inner, kids: vec![Branch::Track(b), Branch::Track(t)] }], kids: vec![] })
		}).collect::<Result<Vec<_>>>()?;
		n.kids.push(Node { name: s.name, meta: title, props: vec![Branch::Compound { name: ".geom".into(), meta: inner, kids: l }], kids: parts });
	}
	if let Some(t) = it.lens {
		let (title, inner) = schema("Camera_v1", ".geom", false);
		n.kids.push(Node { name: "Lens".into(), meta: title, props: vec![Branch::Compound { name: ".geom".into(), meta: inner, kids: vec![Branch::Track(t)] }], kids: vec![] });
	}
	for k in &kids[i] {
		let mut k = node(pen, items, kids, *k)?;
		// a shape and a child may have the same name
		while n.kids.iter().any(|x| x.name == k.name) {
			k.name.push('_');
		}
		n.kids.push(k);
	}
	Ok(n)
}
