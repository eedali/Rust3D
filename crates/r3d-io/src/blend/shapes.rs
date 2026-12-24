//! What objects show besides meshes and curves: lattices, hair, points, metaballs, surfaces, drawings.
use super::data::values;
use super::file::At;
use super::{Import, mat4, rna, v3, v4};
use glam::{Mat4, Quat, Vec3, Vec4};
use r3d_core::{AttrData, BlendMode, CapStyle, Collection, DataRef, Domain, Drawing, DrawingFrame, DrawingLayer, Hair, Id, Lattice, Mesh, Modifier, Object, Stroke, Value, attr};
use r3d_geom::curve::surface;
use rustc_hash::FxHashMap;

/// Attributes of points, curves and layers, whatever version wrote them. `old`: fields of custom data by their domain.
fn attributes(a: &At, storage: &str, old: &[(&str, i64)], count: &dyn Fn(i64) -> usize) -> FxHashMap<String, (i64, AttrData)> {
	let mut out = FxHashMap::default();
	for x in a.array(&format!("{storage}.dna_attributes")).into_iter().take(a.i(&format!("{storage}.dna_attributes_num")).max(0) as usize) {
		let d = x.i("domain");
		if let Some(v) = values(true, x.i("data_type"), x.raw("data>data"), count(d)) {
			out.insert(x.str("name"), (d, v));
		}
	}
	for (field, d) in old {
		for l in a.array(&format!("{field}.layers")).into_iter().take(a.i(&format!("{field}.totlayer")).max(0) as usize) {
			if let Some(v) = values(false, l.i("type"), l.raw("data"), count(*d)) {
				out.entry(l.str("name")).or_insert((*d, v));
			}
		}
	}
	out
}
const POINT: i64 = 0;
const CURVE: i64 = 4;
const LAYER: i64 = 6;
/// Points in rows, as hair and drawings have them.
struct Rows {
	offsets: Vec<u32>,
	attrs: FxHashMap<String, (i64, AttrData)>,
}
impl Rows {
	fn of(a: &At) -> Rows {
		let n = |l: &[&str]| l.iter().find(|f| a.has(f)).map_or(0, |f| a.i(f).max(0) as usize);
		let (points, curves) = (n(&["geometry.point_num", "geometry.point_size"]), n(&["geometry.curve_num", "geometry.curve_size"]));
		let mut offsets: Vec<u32> = a.raw("geometry.curve_offsets").as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).take(curves + 1).collect();
		if offsets.len() != curves + 1 || offsets.last() != Some(&(points as u32)) || offsets.windows(2).any(|w| w[0] > w[1]) {
			offsets = vec![0];
		}
		let attrs = attributes(a, "geometry.attribute_storage", &[("geometry.point_data", POINT), ("geometry.curve_data", CURVE)], &|d| match d { POINT => points, CURVE => curves, _ => usize::MAX });
		Rows { offsets, attrs }
	}
	fn vec3(&self, n: &str) -> Option<&[Vec3]> {
		match self.attrs.get(n) { Some((POINT, AttrData::Vec3(v))) => Some(v), _ => None }
	}
	fn vec4(&self, n: &str, d: i64) -> Option<&[Vec4]> {
		match self.attrs.get(n) { Some((e, AttrData::Vec4(v))) if *e == d => Some(v), _ => None }
	}
	fn f32(&self, n: &str, d: i64) -> Option<&[f32]> {
		match self.attrs.get(n) { Some((e, AttrData::F32(v))) if *e == d => Some(v), _ => None }
	}
	/// Whole numbers and switches of the curves.
	fn int(&self, n: &str, i: usize) -> i32 {
		match self.attrs.get(n) { Some((CURVE, AttrData::I32(v))) => v[i], Some((CURVE, AttrData::Bool(v))) => v[i] as i32, _ => 0 }
	}
}
/// Name without the number at its end: `Blob.001` belongs to `Blob`.
fn family(n: &str) -> &str {
	n.rsplit_once('.').filter(|x| !x.1.is_empty() && x.1.bytes().all(|b| b.is_ascii_digit())).map_or(n, |x| x.0)
}

impl<'a> Import<'a> {
	/// Data of the kinds in this file. None: another kind.
	pub fn shape(&mut self, d: &At<'a>, kind: &str) -> Option<DataRef> {
		let k = d.address_of();
		if let Some(r) = self.shapes.get(&k) {
			return Some(*r);
		}
		let r: DataRef = match kind {
			"lattice" => {
				let l = self.lattice(d);
				self.doc.lattices.add(l).into()
			}
			"curves" => {
				let h = self.hair(d);
				self.doc.hairs.add(h).into()
			}
			"pointcloud" => {
				let m = self.dust(d);
				self.doc.meshes.add(m).into()
			}
			"meta" => {
				let m = self.balls(d);
				self.doc.meshes.add(m).into()
			}
			"surface" => {
				let m = self.surface(d);
				self.doc.meshes.add(m).into()
			}
			"greasepencil" => {
				let x = self.drawing(d);
				self.doc.drawings.add(x).into()
			}
			_ => return None,
		};
		self.shapes.insert(k, r);
		Some(r)
	}
	fn lattice(&mut self, a: &At<'a>) -> Lattice {
		let n = |f: &str| a.i(f).clamp(1, 64);
		let (u, v, w) = (n("pntsu"), n("pntsv"), n("pntsw"));
		let kind = |p: &str| rna::word(a, "Lattice", p).trim_start_matches("key_").to_string();
		let l = [kind("interpolation_type_u"), kind("interpolation_type_v"), kind("interpolation_type_w")];
		if l.iter().zip([u, v, w]).any(|(k, n)| n > 1 && *k != l[0]) {
			self.note(format!("lattice {}: every direction has its own interpolation there, here the first one counts for all", a.id()));
		}
		let side = |n: i64, step: &str| if n > 1 && a.has(step) { ((n - 1) as f32 * a.f(step)).max(1e-4) } else { 1.0 };
		let extent = Vec3::new(side(u, "du"), side(v, "dv"), side(w, "dw")) * self.scale;
		let points = a.array("def").iter().map(|p| v4(p, "vec").truncate() * self.scale).collect();
		let [interpolation, ..] = l;
		Lattice { name: a.id(), points_u: u as i32, points_v: v as i32, points_w: w as i32, interpolation, extent, points, ..Default::default() }
	}
	fn hair(&mut self, a: &At<'a>) -> Hair {
		let r = Rows::of(a);
		let points: Vec<Vec3> = r.vec3("position").unwrap_or_default().iter().map(|p| *p * self.scale).collect();
		let offsets = if points.is_empty() { vec![0] } else { r.offsets.clone() };
		if (0..offsets.len() - 1).any(|i| r.int("curve_type", i) > 1) {
			self.note(format!("hair {}: Bezier and NURBS strands go straight from point to point", a.id()));
		}
		let roots = match r.attrs.get("surface_uv_coordinate") { Some((CURVE, AttrData::Vec2(v))) => v.clone(), _ => Default::default() };
		let radii: Vec<f32> = r.f32("radius", POINT).unwrap_or_default().iter().map(|v| v * self.scale).collect();
		// without radii it is one centimetre
		let radii = if radii.len() == points.len() { radii } else { vec![0.01 * self.scale; points.len()] };
		Hair { name: a.id(), points: points.into(), offsets: offsets.into(), radii: radii.into(), roots, surface: self.objects.get(&a.key("surface")).copied().unwrap_or(Id::NONE), materials: self.materials_of(a), props: self.props(a), ..Default::default() }
	}
	fn dust(&mut self, a: &At<'a>) -> Mesh {
		let n = a.i("totpoint").max(0) as usize;
		let l = attributes(a, "attribute_storage", &[("pdata", POINT)], &|_| n);
		let mut m = Mesh { name: a.id(), face_offsets: vec![0].into(), ..Default::default() };
		if let Some((_, AttrData::Vec3(p))) = l.get("position") {
			m.positions = p.iter().map(|p| *p * self.scale).collect();
			for (n, (_, v)) in l.into_iter().filter(|x| x.0 != "position" && !x.0.starts_with('.')) {
				let v = match v { AttrData::F32(r) if n == "radius" => AttrData::F32(r.iter().map(|r| r * self.scale).collect()), v => v };
				m.set_attr(&n, Domain::Vertex, v);
			}
		}
		m.materials = self.materials_of(a);
		self.note(format!("{}: a cloud of points comes as a mesh of vertices with their radius", a.id()));
		m
	}
	/// The balls as vertices; `melt` gives them their surface.
	fn balls(&mut self, a: &At<'a>) -> Mesh {
		let s = self.scale;
		let l: Vec<At> = a.list("elems").into_iter().filter(|e| e.i("flag") & 8 == 0).collect();
		let mut m = Mesh { name: a.id(), positions: l.iter().map(|e| Vec3::new(e.f("x"), e.f("y"), e.f("z")) * s).collect(), face_offsets: vec![0].into(), ..Default::default() };
		let mut put = |n: &str, d: AttrData| {
			m.set_attr(n, Domain::Vertex, d);
		};
		put("radius", AttrData::F32(l.iter().map(|e| e.f("rad") * s).collect()));
		put("stiffness", AttrData::F32(l.iter().map(|e| e.f("s")).collect()));
		put("negative", AttrData::Bool(l.iter().map(|e| (e.i("flag") & 2 != 0) as u8).collect()));
		put("form", AttrData::I32(l.iter().map(|e| match e.i("type") { 4 => 1, 5 => 2, 6 => 3, 7 => 4, _ => 0 }).collect()));
		// an ellipsoid has a stretch there, the others a length
		put("size", AttrData::Vec3(l.iter().map(|e| Vec3::new(e.f("expx"), e.f("expy"), e.f("expz")) * if e.i("type") == 6 { 1.0 } else { s }).collect()));
		let turn = |e: &At| e.floats::<4>("quat").map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[1], q[2], q[3], q[0]));
		put("rotation", AttrData::Vec4(l.iter().map(|e| Vec4::from(turn(e))).collect()));
		m.materials = self.materials_of(a);
		m
	}
	/// Metaballs of one family melt together, and the first of them shows the surface.
	pub fn melt(&mut self, o: &mut Object, a: &At<'a>, d: &At<'a>) {
		let of = |n: &str| (n.len(), n.to_string());
		let mut l: Vec<(String, Id<Object>)> = self.f.ids("OB").filter(|x| rna::word(x, "Object", "type") == "meta" && family(&x.id()) == family(&a.id())).filter_map(|x| Some((x.id(), *self.objects.get(&x.address_of())?))).collect();
		l.sort_by_key(|x| of(&x.0));
		if l.first().is_some_and(|x| x.0 != a.id()) {
			return;
		}
		let mut m = Modifier { name: "Metaballs".into(), kind: "metaballs".into(), ..Default::default() };
		let mut set = |n: &str, v: Value| {
			m.params.insert(n.into(), v);
		};
		set("resolution", Value::Float((d.f("wiresize") * self.scale) as f64));
		set("render_resolution", Value::Float((d.f("rendersize") * self.scale) as f64));
		set("threshold", Value::Float(d.f("thresh") as f64));
		if l.len() > 1 {
			let c = self.doc.collections.add(Collection { name: format!("{} balls", family(&a.id())), objects: l.iter().map(|x| x.1).collect(), ..Default::default() });
			set("collection", Value::Ref(c.into()));
		}
		o.modifiers.insert(0, m);
	}
	fn surface(&mut self, a: &At<'a>) -> Mesh {
		let mut all: Vec<Mesh> = Vec::new();
		for n in a.list("nurb") {
			let b = |w: &str| rna::yes(&n, "Spline", w);
			let c = |f: &str| n.i(f).max(1) as usize;
			let points = n.array("bp").iter().map(|p| { let v = v4(p, "vec"); (v.truncate() * self.scale).extend(v.w) }).collect();
			let net = surface::Net { points, count: [c("pntsu"), c("pntsv")], order: [c("orderu"), c("orderv")], cyclic: [b("use_cyclic_u"), b("use_cyclic_v")], endpoint: [b("use_endpoint_u"), b("use_endpoint_v")], bezier: [b("use_bezier_u"), b("use_bezier_v")], resolution: [c("resolu"), c("resolv")] };
			let Some(mut m) = surface::mesh(&net) else { continue };
			if n.i("mat_nr") != 0 {
				let k = vec![n.i("mat_nr") as i32; m.faces()];
				m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(k.into()));
			}
			all.push(m);
		}
		self.note(format!("{}: a NURBS surface comes as a mesh", a.id()));
		let mut m = r3d_geom::flat::join(&all.iter().map(|m| (m, Mat4::IDENTITY)).collect::<Vec<_>>());
		(m.name, m.materials) = (a.id(), self.materials_of(a));
		if m.face_offsets.is_empty() {
			m.face_offsets = vec![0].into();
		}
		m
	}

	// ---- drawings
	fn drawing(&mut self, a: &At<'a>) -> Drawing {
		let list = |p: &str, n: usize| a.pointers(p, n);
		let mats = list("material_array", a.i("material_array_size").clamp(0, 32767) as usize);
		let inks: Vec<Pen> = mats.iter().map(|m| m.as_ref().map_or_else(Pen::default, Pen::of)).collect();
		let drawings: Vec<Option<At>> = list("drawing_array", a.i("drawing_array_size").max(0) as usize);
		let mut out = Drawing { name: a.id(), materials: mats.into_iter().map(|m| m.map_or(Id::NONE, |m| self.material(&m))).collect(), props: self.props(a), ..Default::default() };
		// ---- the tree of layers, from bottom to top
		let mut order: Vec<(At, String)> = Vec::new();
		fn below<'a>(g: &At<'a>, up: &str, out: &mut Vec<(At<'a>, String)>) {
			for n in g.list("children") {
				out.push((n, up.into()));
				if n.i(if n.has("base.type") { "base.type" } else { "type" }) == 1 {
					let name = n.str(if n.has("base.name") { "base.name" } else { "name" });
					below(&n, &name, out);
				}
			}
		}
		if let Some(g) = a.ptr("root_group_ptr") {
			below(&g, "", &mut order);
		}
		let layers = order.iter().filter(|(n, _)| n.i("base.type") == 0).count();
		let more = attributes(a, "attribute_storage", &[("layers_data", LAYER)], &|_| layers);
		let mut k = 0;
		for (n, up) in &order {
			let flag = n.i("base.flag");
			let mut l = DrawingLayer { name: n.str("base.name"), parent: up.clone(), visible: flag & 1 == 0, locked: flag & 2 != 0, group: n.i("base.type") == 1, use_onion_skin: flag & 32 == 0, ..Default::default() };
			if l.group {
				out.layers.push(l);
				continue;
			}
			let i = k;
			k += 1;
			l.opacity = n.f("opacity");
			if flag & 16 != 0 {
				self.note("lamps do not shine on drawings here: their layers show their own colours");
			}
			let mode = [BlendMode::Normal, BlendMode::HardLight, BlendMode::Add, BlendMode::Subtract, BlendMode::Multiply];
			l.blend = mode.get(n.i("blend_mode").max(0) as usize).copied().unwrap_or_else(|| {
				self.note(format!("layer {}: there is no blending by division here", l.name));
				BlendMode::Normal
			});
			(l.location, l.rotation, l.scale) = (v3(n, "translation") * self.scale, v3(n, "rotation"), v3(n, "scale"));
			if let Some(p) = self.objects.get(&n.key("parent")) {
				l.follow = *p;
				l.follow_bone = n.str("parsubstr");
				let mut inv = mat4(n, "parentinv");
				inv.w_axis = (inv.w_axis.truncate() * self.scale).extend(1.0);
				let own = inv * Mat4::from_translation(l.location) * Mat4::from_mat3(r3d_core::euler_mat(l.rotation, r3d_core::RotationMode::Xyz)) * Mat4::from_scale(l.scale);
				let (s, r, t) = r3d_core::decompose(own);
				(l.location, l.rotation, l.scale) = (t, r3d_core::data::mat_euler(r, r3d_core::RotationMode::Xyz), s);
			}
			if let Some((_, AttrData::Vec4(t))) = more.get("tint_color") {
				(l.tint, l.tint_factor) = (t[i].truncate(), t[i].w);
			}
			let wider = match more.get("radius_offset") { Some((_, AttrData::F32(v))) => v[i], _ => 0.0 };
			if flag & 128 == 0 {
				let masks = n.list("masks");
				l.masks = masks.iter().filter(|m| m.i("flag") & 1 == 0).map(|m| m.str("layer_name")).collect();
				l.invert_mask = !masks.is_empty() && masks.iter().all(|m| m.i("flag") & 2 != 0);
			}
			// ---- its drawings over time
			let frames: Vec<i32> = n.raw("frames_storage.keys").as_chunks::<4>().0.iter().map(|b| i32::from_le_bytes(*b)).take(n.i("frames_storage.size").max(0) as usize).collect();
			let mut l2: Vec<DrawingFrame> = frames.iter().zip(n.array("frames_storage.values")).map(|(f, v)| {
				let d = usize::try_from(v.i("drawing_index")).ok().and_then(|i| drawings.get(i).copied().flatten()).filter(|d| d.i("base.type") == 0);
				DrawingFrame { frame: *f, strokes: d.map_or_else(Vec::new, |d| self.strokes(&d, &inks, wider)).into(), ..Default::default() }
			}).collect();
			l2.sort_by_key(|f| f.frame);
			l.frames = l2;
			out.layers.push(l);
		}
		out.active_layer = out.layers.iter().rev().find(|l| !l.group).map(|l| l.name.clone()).unwrap_or_default();
		if inks.iter().any(|p| p.lost) {
			self.note(format!("{}: pictures and gradients of its materials are plain colours here", out.name));
		}
		out
	}
	fn strokes(&mut self, d: &At<'a>, inks: &[Pen], wider: f32) -> Vec<Stroke> {
		let r = Rows::of(d);
		let s = self.scale;
		let Some(p) = r.vec3("position") else { return Vec::new() };
		let (radius, opacity, color) = (r.f32("radius", POINT), r.f32("opacity", POINT), r.vec4("vertex_color", POINT));
		let (left, right) = (r.vec3("handle_left"), r.vec3("handle_right"));
		let (fill, through, soft) = (r.vec4("fill_color", CURVE), r.f32("fill_opacity", CURVE), r.f32("softness", CURVE));
		let plain = Pen::default();
		// since 5.2 every curve says itself what it shows, and the materials only have the colours
		let own = d.version() >= 502 || ["fill_id", "hide_stroke"].iter().any(|n| r.attrs.contains_key(*n));
		let mut out: Vec<(i32, Stroke)> = Vec::new();
		for (i, w) in r.offsets.windows(2).enumerate() {
			let c = w[0] as usize..w[1] as usize;
			if c.is_empty() {
				continue;
			}
			let mat = r.int("material_index", i).max(0);
			let pen = inks.get(mat as usize).unwrap_or(&plain);
			let wide: Vec<f32> = c.clone().map(|i| (radius.map_or(0.01, |r| r[i]) + wider).max(0.0) * s).collect();
			let most = wide.iter().fold(0.0f32, |a, b| a.max(*b));
			let mut x = Stroke { points: p[c.clone()].iter().map(|p| *p * s).collect(), width: 2.0 * most, material: mat, cyclic: r.int("cyclic", i) != 0, visible: !pen.hidden, stroke: if own { r.int("hide_stroke", i) == 0 } else { pen.line }, stroke_color: pen.color, fill: if own { r.int("fill_id", i) != 0 } else { pen.area }, fill_color: pen.fill, ..Default::default() };
			if most > 0.0 && wide.iter().any(|w| *w != most) {
				x.pressure = wide.iter().map(|w| w / most).collect();
			}
			if let Some(o) = opacity.map(|o| &o[c.clone()]).filter(|o| o.iter().any(|o| *o != 1.0)) {
				x.opacity = o.to_vec().into();
			}
			if let Some(v) = color.map(|v| &v[c.clone()]).filter(|v| v.iter().any(|v| v.w > 0.0)) {
				x.colors = v.to_vec().into();
			}
			if let Some(f) = fill.map(|f| f[i]) {
				x.fill_color = x.fill_color.truncate().lerp(f.truncate(), f.w).extend(x.fill_color.w);
			}
			x.fill_color.w *= through.map_or(1.0, |t| t[i]);
			x.hardness = 1.0 - soft.map_or(0.0, |v| v[i]);
			if r.int("start_cap", i) != 0 {
				x.cap = CapStyle::Butt;
			}
			match (r.int("curve_type", i), left, right) {
				(2, Some(a), Some(b)) => x.handles = c.clone().map(|i| { let (a, b) = (a[i] * s, b[i] * s); [a.x, a.y, a.z, b.x, b.y, b.z] }).collect(),
				(0, ..) => x.handles = through_points(&x.points, x.cyclic).into(),
				(3, ..) => self.note("NURBS lines of drawings go straight from point to point"),
				_ => {}
			}
			// curves with one number fill together: the later ones are holes
			let group = r.int("fill_id", i);
			let x = match out.iter_mut().find(|o| group != 0 && o.0 == group && o.1.material == mat && o.1.cyclic && x.cyclic && o.1.handles.is_empty() == x.handles.is_empty()) {
				Some((_, o)) => {
					add_contour(o, &x);
					continue;
				}
				None => x,
			};
			out.push((group, x));
		}
		out.into_iter().map(|o| o.1).collect()
	}
}
/// Handles of a curve that goes smoothly through its points.
fn through_points(p: &[Vec3], cyclic: bool) -> Vec<[f32; 6]> {
	let n = p.len() as isize;
	let at = |i: isize| if cyclic { p[i.rem_euclid(n) as usize] } else { p[i.clamp(0, n - 1) as usize] };
	(0..n).map(|i| { let d = (at(i + 1) - at(i - 1)) / 6.0; let (a, b) = (at(i) - d, at(i) + d); [a.x, a.y, a.z, b.x, b.y, b.z] }).collect()
}
fn add_contour(o: &mut Stroke, x: &Stroke) {
	let (n, k) = (o.points.len(), x.points.len());
	// widths are shares of the widest line
	let most = o.width.max(x.width);
	let wide = |s: &Stroke| -> Vec<f32> { (0..s.points.len()).map(|i| s.pressure.get(i).copied().unwrap_or(1.0) * if most > 0.0 { s.width / most } else { 1.0 }).collect() };
	let all = [wide(o), wide(x)].concat();
	if !o.pressure.is_empty() || !x.pressure.is_empty() || o.width != x.width {
		o.pressure = all.into();
	}
	o.width = most;
	let join = |a: &[f32], b: &[f32]| if a.is_empty() && b.is_empty() { Vec::new() } else { [if a.is_empty() { vec![1.0; n] } else { a.to_vec() }, if b.is_empty() { vec![1.0; k] } else { b.to_vec() }].concat() };
	o.opacity = join(&o.opacity, &x.opacity).into();
	if !o.colors.is_empty() || !x.colors.is_empty() {
		let of = |c: &[Vec4], n: usize| if c.is_empty() { vec![Vec4::ZERO; n] } else { c.to_vec() };
		o.colors = [of(&o.colors, n), of(&x.colors, k)].concat().into();
	}
	o.handles = [&o.handles[..], &x.handles[..]].concat().into();
	o.points = [&o.points[..], &x.points[..]].concat().into();
	let mut c = o.contours.to_vec();
	c.push(n as u32);
	o.contours = c.into();
}
/// What a material says about drawings.
struct Pen {
	line: bool,
	area: bool,
	hidden: bool,
	color: Vec4,
	fill: Vec4,
	lost: bool,
}
impl Default for Pen {
	fn default() -> Self {
		Pen { line: true, area: false, hidden: false, color: Vec4::new(0.0, 0.0, 0.0, 1.0), fill: Vec4::ONE, lost: false }
	}
}
impl Pen {
	fn of(m: &At) -> Pen {
		let Some(g) = m.ptr("gp_style") else { return Pen::default() };
		let f = g.i("flag");
		Pen { line: f & 256 != 0, area: f & 512 != 0, hidden: f & 2 != 0, color: v4(&g, "stroke_rgba"), fill: v4(&g, "fill_rgba"), lost: f & 256 != 0 && g.i("stroke_style") != 0 || f & 512 != 0 && g.i("fill_style") != 0 }
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn families() {
		assert_eq!([super::family("Blob.001"), super::family("Blob"), super::family("a.b"), super::family("a.")], ["Blob", "Blob", "a.b", "a."]);
	}
}
