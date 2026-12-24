//! An Alembic archive as a USD layer.
use super::ogawa::{File, Kind, Obj, Pod, Prop, Values, meta};
use crate::gltf_in::Settings;
use crate::usd::{self, Edit, Layer, Prim, V};
use anyhow::{Context, Result};
use glam::{DMat4, DVec3};
use r3d_core::{Document, Id, Object};
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;

pub fn read(doc: &mut Document, path: &Path, set: &Settings) -> Result<(Vec<Id<Object>>, Vec<String>)> {
	let f = File::open(std::fs::read(path)?)?;
	// ---- the rhythm of the samples tells the frame rate; samples between frames are a multiple of it
	let fps = doc.active_scene().fps;
	let rate = f.times.iter().skip(1).filter(|t| t.even() && t.cycle > 1e-6).map(|t| 1.0 / t.cycle).find(|r| *r > 1.5).map_or(fps, |r| if (r - r.round()).abs() < 1e-2 { r.round() } else { r });
	// newer files say it outright; there may be several samples in a frame
	let rate = meta(&f.about, "FramesPerTimeUnit").and_then(|v| v.parse().ok()).filter(|v: &f64| *v > 0.5 && *v < 1000.0).unwrap_or(rate);
	let mut a = Abc { f: &f, rate, known: Default::default(), ints: Default::default(), notes: vec![], copies: vec![], surfaces: vec![], range: (f64::MAX, f64::MIN) };
	let mut root: Vec<Prim> = Vec::new();
	for o in &f.top.kids {
		a.object(o, &format!("/{}", o.name), &mut root)?;
	}
	// ---- copies of what stands elsewhere
	let copies = std::mem::take(&mut a.copies);
	let mut l = Layer { meta: vec![], prims: root };
	for (at, from) in copies {
		let Some(p) = l.prim(&from).cloned() else { continue };
		if let Some(to) = prim(&mut l.prims, &at) {
			(to.kind, to.meta, to.props, to.kids) = (p.kind, p.meta, p.props, p.kids);
		}
	}
	if !a.surfaces.is_empty() {
		let mut s = Prim::new("Scope", "Face_Set_Materials");
		s.kids = a.surfaces.iter().map(|n| Prim::new("Material", n)).collect();
		l.prims.push(s);
	}
	let num = |v: f64| V::Num(v);
	l.meta = vec![("metersPerUnit".into(), num(1.0)), ("upAxis".into(), V::Word("Y".into())), ("timeCodesPerSecond".into(), num(rate)), ("framesPerSecond".into(), num(rate))];
	if a.range.1 > a.range.0 {
		l.meta.extend([("startTimeCode".into(), num(a.range.0)), ("endTimeCode".into(), num(a.range.1))]);
	}
	let notes = std::mem::take(&mut a.notes);
	usd::read_layer(doc, l, notes, path, set)
}
fn prim<'a>(l: &'a mut [Prim], path: &str) -> Option<&'a mut Prim> {
	let (n, rest) = path.trim_start_matches('/').split_once('/').map_or((path.trim_start_matches('/'), None), |(a, b)| (a, Some(b)));
	let p = l.iter_mut().find(|p| p.name == n)?;
	match rest {
		Some(r) => prim(&mut p.kids, r),
		None => Some(p),
	}
}
fn scope(m: &str) -> &'static str {
	match meta(m, "geoScope") {
		Some("fvr") => "faceVarying",
		Some("uni") => "uniform",
		Some("con") => "constant",
		_ => "vertex",
	}
}
fn word(w: &str) -> V {
	V::Word(w.into())
}

struct Abc<'a> {
	f: &'a File,
	rate: f64,
	/// what was read already, by its place in the file
	known: FxHashMap<(u64, u8), Arc<Vec<f32>>>,
	ints: FxHashMap<u64, Arc<Vec<i32>>>,
	notes: Vec<String>,
	copies: Vec<(String, String)>,
	surfaces: Vec<String>,
	range: (f64, f64),
}
impl Abc<'_> {
	fn floats(&mut self, v: &Values, i: usize, comps: u8) -> Result<V> {
		let k = (v.place(i), comps);
		if let Some(x) = self.known.get(&k) {
			return Ok(V::Floats(x.clone(), comps));
		}
		let x = Arc::new(self.f.floats(v, i)?);
		self.known.insert(k, x.clone());
		Ok(V::Floats(x, comps))
	}
	fn ints(&mut self, v: &Values, i: usize) -> Result<Arc<Vec<i32>>> {
		let k = v.place(i);
		if let Some(x) = self.ints.get(&k) {
			return Ok(x.clone());
		}
		let x = Arc::new(self.f.ints(v, i)?);
		self.ints.insert(k, x.clone());
		Ok(x)
	}
	/// All samples of a property; the same value again is no new sample.
	fn put(&mut self, p: &mut Prim, ty: &str, name: &str, v: &Values, get: &mut dyn FnMut(&mut Self, usize) -> Result<V>) -> Result<()> {
		let first = get(self, 0)?;
		let a = p.set(ty, name, first.clone());
		if v.still() {
			return Ok(());
		}
		let times = self.f.times.get(v.times).context("a property has no times")?;
		let mut l = Vec::with_capacity(v.count);
		for i in 0..v.count {
			let t = times.at(i) * self.rate;
			let t = if (t - t.round()).abs() < 1e-4 { t.round() } else { t };
			l.push((t, if i == 0 { first.clone() } else { get(self, i)? }));
		}
		self.range = (self.range.0.min(l[0].0), self.range.1.max(l[l.len() - 1].0));
		a.value = None;
		a.samples = l;
		Ok(())
	}
	fn object(&mut self, o: &Obj, path: &str, out: &mut Vec<Prim>) -> Result<()> {
		let schema = o.schema();
		let base = schema.rsplit_once("_v").map_or(schema, |s| s.0);
		let mut p = Prim::new("Xform", &o.name);
		if let Some(from) = o.prop(".instanceSource").and_then(Prop::values) {
			self.copies.push((path.into(), self.f.texts(from, 0)?.swap_remove(0)));
			out.push(p);
			return Ok(());
		}
		if let Some(v) = o.prop("visible").and_then(Prop::values).filter(|v| v.count > 0) {
			let f = self.f;
			self.put(&mut p, "token", "visibility", v, &mut |_, i| Ok(word(if f.numbers(v, i)?.first() == Some(&0.0) { "invisible" } else { "inherited" })))?;
		}
		let geom = o.prop(".geom");
		match (base, geom) {
			("AbcGeom_Xform", _) => {
				if let Some(x) = o.prop(".xform") {
					self.place(x, &mut p)?;
					self.extras(x, &mut p)?;
				}
			}
			("AbcGeom_PolyMesh" | "AbcGeom_SubD", Some(g)) => self.mesh(o, g, base == "AbcGeom_SubD", path, &mut p)?,
			("AbcGeom_Curve", Some(g)) => self.curves(g, &mut p)?,
			("AbcGeom_Camera", Some(g)) => self.camera(g, &mut p)?,
			("AbcGeom_Points", Some(g)) => {
				p.kind = "Points".into();
				let v = g.prop("P").and_then(Prop::values).context("points without places")?;
				p.set("point3f[]", "points", self.floats(v, 0, 3)?);
				if let Some(v) = g.prop(".widths").and_then(|w| w.prop(".vals").or(Some(w))).and_then(Prop::values) {
					p.set("float[]", "widths", self.floats(v, 0, 1)?);
				}
				if !v.still() {
					self.notes.push(format!("the points of '{path}' stand still; their movement was not read"));
				}
			}
			("AbcGeom_FaceSet", _) => return Ok(()),
			("AbcGeom_Light" | "AbcGeom_NuPatch", _) => self.notes.push(format!("'{path}' is a {}, which is not read", &base[8..])),
			_ => {}
		}
		if let Some(g) = geom {
			self.extras(g, &mut p)?;
		}
		let mut kids = Vec::new();
		for k in &o.kids {
			self.object(k, &format!("{path}/{}", k.name), &mut kids)?;
		}
		p.kids.extend(kids);
		out.push(p);
		Ok(())
	}
	/// `.xform`: operations, the first one is the outermost.
	fn place(&mut self, x: &Prop, p: &mut Prim) -> Result<()> {
		let f = self.f;
		let mut order = Vec::new();
		if let Some(v) = x.prop(".inherits").and_then(Prop::values).filter(|v| v.count > 0) && f.numbers(v, 0)?.first() == Some(&0.0) {
			order.push("!resetXformStack!".to_string());
		}
		if let (Some(o), Some(v)) = (x.prop(".ops").and_then(Prop::values), x.prop(".vals").and_then(Prop::values)) && v.count > 0 {
			let ops = f.numbers(o, 0)?;
			let get = |i: usize| -> Result<DMat4> {
				let v = f.numbers(v, i)?;
				let mut m = DMat4::IDENTITY;
				let mut at = 0;
				for o in &ops {
					let kind = *o as u8 >> 4;
					let n = [3, 3, 4, 16, 1, 1, 1].get(kind as usize).copied().context("an unknown transform")?;
					let a = v.get(at..at + n).context("a transform without its numbers")?;
					at += n;
					m *= match kind {
						0 => DMat4::from_scale(DVec3::from_slice(a)),
						1 => DMat4::from_translation(DVec3::from_slice(a)),
						2 => DMat4::from_axis_angle(DVec3::from_slice(a).try_normalize().unwrap_or(DVec3::Z), a[3].to_radians()),
						3 => DMat4::from_cols_slice(a),
						4 => DMat4::from_rotation_x(a[0].to_radians()),
						5 => DMat4::from_rotation_y(a[0].to_radians()),
						_ => DMat4::from_rotation_z(a[0].to_radians()),
					};
				}
				Ok(m)
			};
			self.put(p, "matrix4d", "xformOp:transform", v, &mut |_, i| Ok(V::Tuple(get(i)?.to_cols_array().to_vec())))?;
			order.push("xformOp:transform".into());
		}
		if !order.is_empty() {
			p.uniform("token[]", "xformOpOrder", V::Words(Arc::new(order)));
		}
		Ok(())
	}
	/// Custom properties.
	fn extras(&mut self, x: &Prop, p: &mut Prim) -> Result<()> {
		for k in x.prop(".userProperties").map(Prop::kids).unwrap_or_default() {
			let Some(v) = k.values().filter(|v| v.count > 0) else { continue };
			let (ty, v) = if v.pod == Pod::Text { ("string", word(&self.f.texts(v, 0)?.join(", "))) } else if v.pod == Pod::Wide { continue } else {
				let l = self.f.numbers(v, 0)?;
				match (&l[..], v.pod) {
					([a], Pod::Bool) => ("bool", V::Bool(*a != 0.0)),
					([a], Pod::F16 | Pod::F32 | Pod::F64) => ("double", V::Num(*a)),
					([a], _) => ("int", V::Int(*a as i64)),
					(l, _) => ("double3", V::Tuple(l.to_vec())),
				}
			};
			p.set(ty, &format!("userProperties:{}", k.name), v).custom = true;
		}
		Ok(())
	}
	/// Values of a surface: plain, or a list and numbers into it. Returns them laid out.
	fn spread(&mut self, k: &Prop, i: usize, comps: usize) -> Result<Option<V>> {
		if let Kind::Compound(_) = k.kind {
			let (Some(v), Some(n)) = (k.prop(".vals").and_then(Prop::values), k.prop(".indices").and_then(Prop::values)) else { return Ok(None) };
			let (v, n) = (self.floats(v, i, comps as u8)?, self.ints(n, i)?);
			let v = v.floats().unwrap();
			return Ok(Some(V::Floats(Arc::new(n.iter().flat_map(|i| (0..comps).map(move |c| v.get(*i as usize * comps + c).copied().unwrap_or(0.0))).collect()), comps as u8)));
		}
		let Some(v) = k.values().filter(|v| !matches!(v.pod, Pod::Text | Pod::Wide)) else { return Ok(None) };
		self.floats(v, i, comps as u8).map(Some)
	}
	fn mesh(&mut self, o: &Obj, g: &Prop, smooth: bool, path: &str, p: &mut Prim) -> Result<()> {
		p.kind = "Mesh".into();
		let get = |n: &str| g.prop(n).and_then(Prop::values).filter(|v| v.count > 0).with_context(|| format!("the mesh '{path}' has no '{n}'"));
		let (at, index, counts) = (get("P")?, get(".faceIndices")?, get(".faceCounts")?);
		self.put(p, "point3f[]", "points", at, &mut |s, i| s.floats(at, i, 3))?;
		let v = self.ints(counts, 0)?;
		p.set("int[]", "faceVertexCounts", V::Ints(v));
		let v = self.ints(index, 0)?;
		p.set("int[]", "faceVertexIndices", V::Ints(v));
		p.uniform("token", "orientation", word("leftHanded"));
		p.uniform("token", "subdivisionScheme", word(if smooth { "catmullClark" } else { "none" }));
		if smooth {
			for (from, to, n) in [(".creaseIndices", "creaseIndices", 1), (".creaseLengths", "creaseLengths", 1), (".creaseSharpnesses", "creaseSharpnesses", 0), (".cornerIndices", "cornerIndices", 1), (".cornerSharpnesses", "cornerSharpnesses", 0)] {
				if let Some(v) = g.prop(from).and_then(Prop::values).filter(|v| v.count > 0) {
					let v = if n == 1 { V::Ints(self.ints(v, 0)?) } else { self.floats(v, 0, 1)? };
					p.set(if n == 1 { "int[]" } else { "float[]" }, to, v);
				}
			}
		} else if let Some(k) = g.prop("N") && let Some(v) = self.spread(k, 0, 3)? {
			p.set("normal3f[]", "normals", v).with("interpolation", word(scope(&k.meta)));
		}
		if let Some(k) = g.prop("uv") && let Some(v) = self.spread(k, 0, 2)? {
			p.set("texCoord2f[]", "primvars:st", v).with("interpolation", word(scope(&k.meta)));
		}
		for k in g.prop(".arbGeomParams").map(Prop::kids).unwrap_or_default() {
			let v = k.values().or(k.prop(".vals").and_then(Prop::values));
			let Some(v) = v.filter(|v| v.count > 0 && !matches!(v.pod, Pod::Text | Pod::Wide)) else { continue };
			let n = v.extent;
			let what = meta(&k.meta, "interpretation").unwrap_or("");
			let ty = match (n, what) {
				(1, _) => "float[]",
				(2, _) => "texCoord2f[]",
				(3, "rgb") => "color3f[]",
				(3, _) => "vector3f[]",
				(4, _) => "color4f[]",
				_ => continue,
			};
			if let Some(v) = self.spread(k, 0, n)? {
				p.set(ty, &format!("primvars:{}", k.name), v).with("interpolation", word(scope(&k.meta)));
			}
		}
		// ---- parts, usually named by their surfaces
		for s in o.kids.iter().filter(|k| k.schema().starts_with("AbcGeom_FaceSet")) {
			let Some(v) = s.prop(".faceset").and_then(|f| f.prop(".faces")).and_then(Prop::values).filter(|v| v.count > 0) else { continue };
			let mut k = Prim::new("GeomSubset", &s.name);
			k.uniform("token", "elementType", word("face"));
			k.uniform("token", "familyName", word("materialBind"));
			let v = self.ints(v, 0)?;
			k.set("int[]", "indices", V::Ints(v));
			k.rel("material:binding", [format!("/Face_Set_Materials/{}", s.name)]);
			if !self.surfaces.contains(&s.name) {
				self.surfaces.push(s.name.clone());
			}
			p.meta.push(("apiSchemas".into(), V::Edit(Edit { explicit: true, items: vec![word("MaterialBindingAPI")], deleted: vec![] })));
			p.kids.push(k);
		}
		Ok(())
	}
	fn curves(&mut self, g: &Prop, p: &mut Prim) -> Result<()> {
		let get = |n: &str| g.prop(n).and_then(Prop::values).filter(|v| v.count > 0);
		let at = get("P").context("curves without points")?;
		self.put(p, "point3f[]", "points", at, &mut |s, i| s.floats(at, i, 3))?;
		let n = self.ints(get("nVertices").context("curves without counts")?, 0)?;
		p.set("int[]", "curveVertexCounts", V::Ints(n));
		let kind = match get("curveBasisAndType") {
			Some(v) => self.f.numbers(v, 0)?,
			None => vec![0.0; 4],
		};
		let of = |i: usize| kind.get(i).copied().unwrap_or(0.0) as i32;
		p.kind = if of(0) == 2 || get(".knots").is_some() { "NurbsCurves" } else { "BasisCurves" }.into();
		p.uniform("token", "type", word(if of(0) == 1 { "linear" } else { "cubic" }));
		p.uniform("token", "wrap", word(if of(1) == 1 { "periodic" } else { "nonperiodic" }));
		p.uniform("token", "basis", word(match of(2) { 2 => "bspline", 3 => "catmullRom", 1 => "bezier", _ => "bspline" }));
		if let Some(k) = g.prop("width") && let Some(v) = self.spread(k, 0, 1)? {
			p.set("float[]", "widths", v);
		}
		Ok(())
	}
	fn camera(&mut self, g: &Prop, p: &mut Prim) -> Result<()> {
		p.kind = "Camera".into();
		let Some(v) = g.prop(".core").and_then(Prop::values).filter(|v| v.count > 0) else { return Ok(()) };
		// lens in millimetres, film in centimetres; a layer in metres counts both in tenths of its unit
		let f = self.f;
		let parts: [(&str, usize, f64); 7] = [("focalLength", 0, 0.01), ("horizontalAperture", 1, 0.1), ("horizontalApertureOffset", 2, 0.1), ("verticalAperture", 3, 0.1), ("verticalApertureOffset", 4, 0.1), ("fStop", 10, 1.0), ("focusDistance", 11, 1.0)];
		let of = |i: usize, k: usize| -> Result<f64> { f.numbers(v, i)?.get(k).copied().context("a camera without its numbers") };
		for (name, k, by) in parts {
			let same = (1..v.count).all(|i| of(i, k).ok() == of(0, k).ok());
			if same { p.set("float", name, V::Num(of(0, k)? * by)); } else { self.put(p, "float", name, v, &mut |_, i| Ok(V::Num(of(i, k)? * by)))?; }
		}
		p.set("float2", "clippingRange", V::Tuple(vec![of(0, 14)?, of(0, 15)?]));
		Ok(())
	}
}
