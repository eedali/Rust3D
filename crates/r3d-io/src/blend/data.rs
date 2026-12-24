//! What objects show: meshes, curves and text, armatures, lights, cameras.
use super::file::At;
use super::{Import, pick, rna, v3, v4};
use anyhow::{Context, Result, ensure};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::{AreaShape, Armature, AttrData, Bone, Camera, CameraKind, Curve, CurveHandle, CurvePoint, DataRef, Domain, FillMode, Font, Id, Light, LightKind, Material, Mesh, Object, PanoKind, SensorFit, SequenceMode, ShapeKey, Sound, Spline, SplineKind, TextAlign, TextSettings, TreeKind, Value, VelocityUnit, Volume, attr};

fn chunks<const N: usize>(b: &[u8]) -> impl Iterator<Item = [u8; N]> {
	b.as_chunks::<N>().0.iter().copied()
}
fn f32s(b: &[u8]) -> Vec<f32> {
	chunks::<4>(b).map(f32::from_le_bytes).collect()
}
fn i32s(b: &[u8]) -> Vec<i32> {
	chunks::<4>(b).map(i32::from_le_bytes).collect()
}
fn vec3s(b: &[u8]) -> Vec<Vec3> {
	f32s(b).as_chunks::<3>().0.iter().map(|v| Vec3::from_array(*v)).collect()
}
fn linear(c: u8) -> f32 {
	let v = c as f32 / 255.0;
	if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
fn bytes_color(b: &[u8]) -> Vec<Vec4> {
	chunks::<4>(b).map(|c| Vec4::new(linear(c[0]), linear(c[1]), linear(c[2]), c[3] as f32 / 255.0)).collect()
}
/// One layer of data on a mesh, whatever version wrote it.
struct Layer {
	name: String,
	domain: Domain,
	data: AttrData,
}
/// The values of `kind` as both ways of storing number them: attributes of 5.x, custom data layers before.
pub fn values(new: bool, kind: i64, b: &[u8], n: usize) -> Option<AttrData> {
	let k = if new {
		kind
	} else {
		// custom data layers -> attributes
		match kind { 50 => 0, 45 => 1, 11 | 42 => 3, 46 => 4, 10 | 29 | 30 | 34 => 5, 49 => 6, 48 => 7, 17 => 9, 47 => 10, 52 => 11, _ => return None }
	};
	let one = |b: &[u8], size: usize| -> Vec<u8> { if b.len() >= n * size { b[..n * size].to_vec() } else if b.len() == size { b.repeat(n) } else { vec![] } };
	let d = match k {
		0 => AttrData::Bool(one(b, 1).into()),
		1 => AttrData::I32(one(b, 1).iter().map(|v| *v as i8 as i32).collect()),
		3 => AttrData::I32(i32s(&one(b, 4)).into()),
		5 => AttrData::F32(f32s(&one(b, 4)).into()),
		6 => AttrData::Vec2(f32s(&one(b, 8)).as_chunks::<2>().0.iter().map(|v| Vec2::from_array(*v)).collect()),
		7 => AttrData::Vec3(vec3s(&one(b, 12)).into()),
		9 => AttrData::Vec4(bytes_color(&one(b, 4)).into()),
		10 | 11 => AttrData::Vec4(f32s(&one(b, 16)).as_chunks::<4>().0.iter().map(|v| Vec4::from_array(*v)).collect()),
		_ => return None,
	};
	(d.len() == n).then_some(d)
}
/// Length of a bone of an armature in the file.
pub fn bone_length(arm: &At, name: &str) -> f32 {
	let mut todo = arm.list("bonebase");
	while let Some(b) = todo.pop() {
		if b.str("name") == name {
			return v3(&b, "arm_head").distance(v3(&b, "arm_tail"));
		}
		todo.extend(b.list("childbase"));
	}
	0.0
}

impl<'a> Import<'a> {
	/// The data of an object.
	pub fn data(&mut self, d: &At<'a>, o: &At<'a>, kind: &str) -> Result<Option<DataRef>> {
		let k = d.address_of();
		Ok(match kind {
			"mesh" => {
				if let Some(m) = self.meshes.get(&k) {
					return Ok(Some((*m).into()));
				}
				let m = self.mesh(d, o).with_context(|| format!("mesh {}", d.id()))?;
				let id = self.doc.meshes.add(m);
				self.meshes.insert(k, id);
				Some(id.into())
			}
			"curve" | "font" => {
				if let Some(m) = self.curves.get(&k) {
					return Ok(Some((*m).into()));
				}
				let c = self.curve(d, kind == "font");
				let id = self.doc.curves.add(c);
				self.curves.insert(k, id);
				Some(id.into())
			}
			"armature" => {
				let id = *self.armatures.entry(k).or_insert_with(|| self.doc.armatures.add(armature(d, self.scale)));
				Some(id.into())
			}
			"light" => {
				if let Some(l) = self.lights.get(&k) {
					return Ok(Some((*l).into()));
				}
				let mut l = light(d, self.scale);
				l.portal = self.cycles(d).get("is_portal").and_then(Value::as_f64).is_some_and(|v| v != 0.0);
				let id = self.doc.lights.add(l);
				self.lights.insert(k, id);
				if let Some(t) = d.ptr("nodetree").filter(|t| d.i("use_nodes") != 0 && !t.list("nodes").is_empty()) {
					let t = self.tree(&t, TreeKind::Shader, id.into());
					// the graph every light starts with changes nothing
					let start = t.nodes.iter().all(|n| n.kind == "output_light" || n.kind == "emission" && t.input_link(n.id, "Color").is_none() && t.input_link(n.id, "Strength").is_none() && n.inputs.get("Strength").and_then(Value::as_f64) == Some(1.0) && n.inputs.get("Color").is_none_or(|c| *c == Value::Vec4(Vec4::ONE)));
					if !start {
						self.doc.lights.get_mut(id).unwrap().nodes = t;
					}
				}
				Some(id.into())
			}
			"camera" => {
				let id = *self.cameras.entry(k).or_insert_with(|| self.doc.cameras.add(camera(d, self.scale)));
				if let (Some(f), Some(c)) = (self.objects.get(&d.key("dof.focus_object")).copied(), self.doc.cameras.get_mut(id)) {
					c.dof.object = f;
				}
				Some(id.into())
			}
			"speaker" => {
				let x = self.speaker(d, o);
				Some(self.doc.sounds.add(x).into())
			}
			"volume" => {
				if let Some(v) = self.volumes.get(&k) {
					return Ok(Some((*v).into()));
				}
				let v = self.volume(d);
				let id = self.doc.volumes.add(v);
				self.volumes.insert(k, id);
				Some(id.into())
			}
			"empty" => {
				let img = if d.name() == "Image" { self.image(d) } else { None };
				img.map(|i| i.into())
			}
			k => {
				let r = self.shape(d, k);
				if r.is_none() {
					self.note(format!("{}: objects of the kind {k} are not read yet, it comes as an empty", o.id()));
				}
				r
			}
		})
	}
	pub fn materials_of(&mut self, d: &At<'a>) -> Vec<Id<Material>> {
		d.pointers("mat", d.i("totcol").clamp(0, 32767) as usize).into_iter().map(|m| m.map_or(Id::NONE, |m| self.material(&m))).collect()
	}

	fn mesh(&mut self, a: &At<'a>, o: &At<'a>) -> Result<Mesh> {
		let n = |f: &str, g: &str| if a.has(f) { a.i(f) } else { a.i(g) }.max(0) as usize;
		let (nv, ne, nf, nc) = (n("totvert", "verts_num"), n("totedge", "edges_num"), n("totpoly", "faces_num"), n("totloop", "corners_num"));
		let count = |d: Domain| match d { Domain::Vertex => nv, Domain::Edge => ne, Domain::Face => nf, Domain::Corner => nc };
		let mut layers: Vec<Layer> = Vec::new();
		let (mut pos, mut edges): (Vec<Vec3>, Vec<[u32; 2]>) = Default::default();
		let (mut offsets, mut verts, mut cedges): (Vec<u32>, Vec<u32>, Vec<u32>) = Default::default();
		let mut weights: Option<Vec<At<'a>>> = None;
		// ---- attributes, 5.0 and later
		for x in a.array("attribute_storage.dna_attributes").into_iter().take(a.i("attribute_storage.dna_attributes_num").max(0) as usize) {
			let domain = match x.i("domain") { 0 => Domain::Vertex, 1 => Domain::Edge, 2 => Domain::Face, 3 => Domain::Corner, _ => continue };
			let (name, kind) = (x.str("name"), x.i("data_type"));
			let raw = x.raw("data>data");
			match name.as_str() {
				"position" => pos = vec3s(raw),
				".edge_verts" => edges = i32s(raw).as_chunks::<2>().0.iter().map(|e| [e[0] as u32, e[1] as u32]).collect(),
				".corner_vert" => verts = i32s(raw).into_iter().map(|v| v as u32).collect(),
				".corner_edge" => cedges = i32s(raw).into_iter().map(|v| v as u32).collect(),
				_ => {
					if let Some(data) = values(true, kind, raw, count(domain)) {
						layers.push(Layer { name, domain, data });
					}
				}
			}
		}
		// ---- layers of custom data, before that
		for (field, domain) in [("vdata", Domain::Vertex), ("edata", Domain::Edge), ("pdata", Domain::Face), ("ldata", Domain::Corner)] {
			for l in a.array(&format!("{field}.layers")).into_iter().take(a.i(&format!("{field}.totlayer")).max(0) as usize) {
				let (name, kind, raw) = (l.str("name"), l.i("type"), l.raw("data"));
				let items = l.array("data");
				let of = items.first().map_or("", |i| i.name());
				match (of, name.as_str()) {
					("MDeformVert", _) => weights = Some(items),
					("MVert", _) => pos = items.iter().map(|v| v3(v, "co")).collect(),
					("MEdge", _) => old_edges(&items, &mut edges, &mut layers),
					("MPoly", _) => old_faces(&items, &mut offsets, &mut layers),
					("MLoop", _) => (verts, cedges) = items.iter().map(|l| (l.i("v") as u32, l.i("e") as u32)).unzip(),
					("MLoopUV", _) => layers.push(Layer { name, domain, data: AttrData::Vec2(items.iter().map(|u| Vec2::from_array(u.floats::<2>("uv").unwrap_or_default())).collect()) }),
					("MLoopCol" | "MPropCol" | "MCol", _) if kind == 17 => layers.push(Layer { name, domain, data: AttrData::Vec4(bytes_color(raw).into()) }),
					(_, "position") => pos = vec3s(raw),
					(_, ".edge_verts") => edges = i32s(raw).as_chunks::<2>().0.iter().map(|e| [e[0] as u32, e[1] as u32]).collect(),
					(_, ".corner_vert") => verts = i32s(raw).into_iter().map(|v| v as u32).collect(),
					(_, ".corner_edge") => cedges = i32s(raw).into_iter().map(|v| v as u32).collect(),
					_ => {
						if let Some(data) = values(false, kind, raw, count(domain)) {
							let name = match kind { 29 if domain == Domain::Edge => attr::BEVEL_EDGE.into(), 29 => attr::BEVEL_VERT.into(), 30 if domain == Domain::Edge => attr::CREASE.into(), 30 => attr::CREASE_VERT.into(), _ => name };
							layers.push(Layer { name, domain, data });
						}
					}
				}
			}
		}
		// arrays that hang on the mesh itself in old files
		if pos.is_empty() {
			pos = a.array("mvert").iter().map(|v| v3(v, "co")).collect();
		}
		if edges.is_empty() {
			old_edges(&a.array("medge"), &mut edges, &mut layers);
		}
		if offsets.is_empty() {
			old_faces(&a.array("mpoly"), &mut offsets, &mut layers);
		}
		if verts.is_empty() {
			(verts, cedges) = a.array("mloop").iter().map(|l| (l.i("v") as u32, l.i("e") as u32)).unzip();
		}
		if a.has("poly_offset_indices") && a.key("poly_offset_indices") != 0 {
			offsets = i32s(a.raw("poly_offset_indices")).into_iter().map(|v| v as u32).collect();
		}
		if offsets.is_empty() {
			offsets.push(0);
		}
		ensure!(pos.len() == nv && edges.len() == ne && verts.len() == nc && offsets.len() == nf + 1, "{} of {nv} points, {} of {ne} edges, {} of {nc} corners, {} of {nf} faces were found", pos.len(), edges.len(), verts.len(), offsets.len() - 1);
		pos.iter_mut().for_each(|p| *p *= self.scale);
		let mut m = Mesh { name: a.id(), positions: pos.into(), edges: edges.into(), face_offsets: offsets.into(), corner_verts: verts.into(), corner_edges: cedges.into(), ..Default::default() };
		m.check().map_err(anyhow::Error::msg)?;
		// ---- names that differ
		let mut uvs = Vec::new();
		for l in layers {
			let name = match l.name.as_str() {
				"uv_seam" | ".uv_seam" => attr::SEAM.to_string(),
				// kept corner normals of 4.1 and later are packed relative to the smooth ones
				"custom_normal" if !matches!(l.data, AttrData::Vec3(_)) => continue,
				n if n.starts_with(".select") || n.starts_with(".hide") || n.starts_with(".pn.") || n.starts_with(".vs.") || n.starts_with(".es.") => continue,
				"" => continue,
				n => n.to_string(),
			};
			if matches!(l.data, AttrData::Vec2(_)) && l.domain == Domain::Corner {
				uvs.push(name.clone());
			}
			// all faces in slot 0 need no list
			if name == attr::MATERIAL && matches!(&l.data, AttrData::I32(v) if v.iter().all(|v| *v == 0)) {
				continue;
			}
			m.set_attr(&name, l.domain, l.data);
		}
		let named = |f: &str| a.str(f);
		m.active_uv = [named("active_uv_map_attribute"), named("default_uv_map_attribute")].into_iter().find(|n| uvs.contains(n)).or_else(|| uvs.first().cloned()).unwrap_or_default();
		m.active_color = named("active_color_attribute");
		if a.version() < 401 {
			// smooth faces had a flag; the angle of "auto smooth" makes edges sharp
			let auto = (a.i("flag") & (1 << 5) != 0).then(|| a.f("smoothresh"));
			if let Some(angle) = auto.filter(|v| *v < std::f32::consts::PI) {
				sharp_by_angle(&mut m, angle);
			}
		}
		// ---- vertex groups
		let names: Vec<String> = { let l = a.list("vertex_group_names"); if l.is_empty() { o.list("defbase") } else { l } }.iter().map(|g| g.str("name")).collect();
		if let Some(w) = weights.filter(|w| !names.is_empty() && w.len() == nv) {
			let mut g = vec![vec![0.0f32; nv]; names.len()];
			for (v, w) in w.iter().enumerate() {
				for x in w.array("dw").into_iter().take(w.i("totweight").max(0) as usize) {
					if let Some(g) = g.get_mut(x.i("def_nr") as usize) {
						g[v] = x.f("weight");
					}
				}
			}
			for (n, g) in names.iter().zip(g) {
				m.set_attr(&format!("{}{n}", attr::GROUP), Domain::Vertex, AttrData::F32(g.into()));
			}
		} else {
			for n in &names {
				m.set_attr(&format!("{}{n}", attr::GROUP), Domain::Vertex, AttrData::F32(vec![0.0; nv].into()));
			}
		}
		m.active_group = names.get((a.i("vertex_group_active_index") - 1).max(0) as usize).cloned().unwrap_or_default();
		// ---- shape keys
		if let Some(k) = a.ptr("key") {
			let l = k.list("block");
			(m.shape_absolute, m.shape_time) = (k.i("type") == 0, k.f("ctime"));
			let title = |i: i64| l.get(i.max(0) as usize).map(|b| b.str("name")).unwrap_or_default();
			for (i, b) in l.iter().enumerate() {
				let p: Vec<Vec3> = vec3s(b.raw("data")).into_iter().map(|p| p * self.scale).collect();
				if p.len() != nv {
					continue;
				}
				let r = b.i("relative");
				m.shape_keys.push(ShapeKey { name: b.str("name"), value: if i == 0 { 0.0 } else { b.f("curval") }, mute: rna::yes(b, "ShapeKey", "mute"), relative_to: if r <= 0 { String::new() } else { title(r) }, vertex_group: b.str("vgroup"), slider_min: b.f("slidermin"), slider_max: b.f("slidermax"), frame: b.f("pos") * 100.0, positions: p.into() });
			}
		}
		m.materials = self.materials_of(a);
		m.props = self.props(a);
		Ok(m)
	}

	/// The grids of one file come in; a sequence is read while it plays.
	fn volume(&mut self, a: &At<'a>) -> Volume {
		let path = a.file(&a.str("filepath"));
		let mode = [SequenceMode::Clip, SequenceMode::Extend, SequenceMode::Repeat, SequenceMode::PingPong];
		let mut v = Volume { name: a.id(), frame_start: a.i("frame_start") as i32, frame_duration: a.i("frame_duration") as i32, frame_offset: a.i("frame_offset") as i32, sequence_mode: mode[a.i("sequence_mode").clamp(0, 3) as usize], step_size: a.f("render.step_size") * self.scale, ..Default::default() };
		if a.has("velocity_grid") {
			// 5.2 loses the name when somebody sets it, and then looks for the usual one
			v.velocity_grid = Some(a.str("velocity_grid")).filter(|n| !n.is_empty()).unwrap_or(v.velocity_grid);
			v.velocity_unit = if a.i("velocity_unit") == 1 { VelocityUnit::Second } else { VelocityUnit::Frame };
			v.velocity_scale = a.f("velocity_scale");
		}
		v.materials = self.materials_of(a);
		if a.i("is_sequence") != 0 {
			v.path = crate::volume::hashed(&path);
			if self.scale != 1.0 {
				self.note(format!("volume {}: a sequence keeps its own size", a.id()));
			}
			return v;
		}
		let packed = a.ptr("packedfile").map(|p| p.raw("data")).filter(|b| !b.is_empty());
		match packed.map_or_else(|| crate::volume::load(&path), crate::volume::made) {
			Ok((found, notes)) => {
				v.grids = found.grids;
				v.grids.values_mut().for_each(|g| g.transform = Mat4::from_scale(Vec3::splat(self.scale)) * g.transform);
				notes.iter().filter(|n| !n.contains(" cells of ")).for_each(|n| self.note(format!("volume {}: {n}", a.id())));
			}
			Err(e) if !a.str("filepath").is_empty() => {
				self.note(format!("volume {}: {e:#}", a.id()));
				v.path = path.display().to_string();
			}
			Err(_) => {}
		}
		v
	}

	fn curve(&mut self, a: &At<'a>, text: bool) -> Curve {
		let s = self.scale;
		let ty = if text { "TextCurve" } else { "Curve" };
		let mut c = Curve { name: a.id(), flat: rna::word(a, ty, "dimensions") == "2d", extrude: a.f("ext1") * s, offset: (a.f("width") - 1.0) * s, bevel_depth: a.f("ext2") * s, bevel_resolution: a.i("bevresol") as i32, bevel_start: a.f("bevfac1"), bevel_end: a.f("bevfac2"), fill_caps: rna::yes(a, ty, "use_fill_caps"), twist_mode: rna::word(a, ty, "twist_mode"), path_duration: a.i("pathlen") as i32, ..Default::default() };
		c.fill = match a.i("flag") & 6 { 2 => FillMode::Front, 4 => FillMode::Back, 6 => FillMode::Both, _ if c.flat => FillMode::None, _ => FillMode::Half };
		if !c.flat {
			c.fill = if a.i("flag") & 6 == 0 { FillMode::Full } else { FillMode::Half };
		}
		c.bevel_object = self.objects.get(&a.key("bevobj")).copied().unwrap_or(Id::NONE);
		c.taper_object = self.objects.get(&a.key("taperobj")).copied().unwrap_or(Id::NONE);
		for n in a.list("nurb") {
			let kind = match rna::word(&n, "Spline", "type").as_str() { "bezier" => SplineKind::Bezier, "nurbs" => SplineKind::Nurbs, _ => SplineKind::Poly };
			let hand = |p: &At, w: &str| pick::<CurveHandle>(&rna::word(p, "BezierSplinePoint", w)).unwrap_or_default();
			let points: Vec<CurvePoint> = if kind == SplineKind::Bezier {
				n.array("bezt").iter().map(|p| CurvePoint { co: v3(p, "vec[3]") * s, left: v3(p, "vec") * s, right: v3(p, "vec[6]") * s, left_type: hand(p, "handle_left_type"), right_type: hand(p, "handle_right_type"), tilt: p.f("alfa"), radius: p.f("radius"), ..Default::default() }).collect()
			} else {
				if n.i("pntsv") > 1 {
					self.note(format!("curve {}: surfaces of control points are not read", c.name));
					continue;
				}
				n.array("bp").iter().map(|p| {
					let v = v4(p, "vec");
					CurvePoint { co: v.truncate() * s, left: v.truncate() * s, right: v.truncate() * s, weight: v.w, tilt: p.f("alfa"), radius: p.f("radius"), ..Default::default() }
				}).collect()
			};
			let b = |w: &str| rna::yes(&n, "Spline", w);
			c.splines.push(Spline { kind, cyclic: b("use_cyclic_u"), points, resolution: n.i("resolu").max(1) as i32, order: n.i("orderu").clamp(2, 6) as i32, endpoint: b("use_endpoint_u"), bezier: b("use_bezier_u"), smooth: b("use_smooth"), material: n.i("mat_nr") as i32 });
		}
		if text {
			let mut font = Id::NONE;
			if let Some(f) = a.ptr("vfont").filter(|f| !f.str("name").starts_with('<')) {
				font = self.font(&f);
			}
			c.flat = true;
			// there the tallest box of all letters is as high as the size, here the em square
			let k = self.doc.fonts.get(font).and_then(|f| {
				let f = ttf_parser::Face::parse(&f.data, 0).ok()?;
				let b = f.global_bounding_box();
				Some(f.units_per_em() as f32 / (b.y_max as f32 - b.y_min as f32)).filter(|k| *k > 0.0 && k.is_finite())
			}).unwrap_or(0.9374);
			let mut lost = Vec::new();
			let y = rna::word(a, ty, "align_y");
			if !y.is_empty() && y != "top_baseline" {
				lost.push(format!("vertical alignment {y}"));
			}
			if [a.f("xof"), a.f("yof")] != [0.0; 2] {
				lost.push("offset".into());
			}
			let over = rna::word(a, ty, "overflow");
			if !over.is_empty() && over != "none" {
				lost.push(format!("overflow {over}"));
			}
			if !lost.is_empty() {
				self.note(format!("text {}: {} not carried over", c.name, lost.join(", ")));
			}
			c.text = TextSettings {
				enabled: true,
				body: a.str("str"),
				font,
				size: a.f("fsize") * s * k,
				align: match rna::word(a, ty, "align_x").as_str() { "center" => TextAlign::Center, "right" => TextAlign::Right, "justify" | "flush" => TextAlign::Justify, _ => TextAlign::Left },
				shear: a.f("shear"),
				// the same gap for every letter there, by the width of the letter here
				char_spacing: 1.0 + (a.f("spacing") - 1.0) * 0.5 / (0.55 * k),
				word_spacing: a.f("wordspace"),
				line_spacing: a.f("linedist") / k,
				box_width: a.ptr("tb").map_or(0.0, |b| b.f("w")) * s,
			};
		}
		c.materials = self.materials_of(a);
		c.props = self.props(a);
		c
	}
	fn speaker(&mut self, a: &At<'a>, o: &At<'a>) -> Sound {
		let s = self.scale;
		let mut x = Sound {
			name: a.id(),
			mute: a.i("flag") & 2 != 0,
			volume: a.f("volume"),
			pitch: a.f("pitch").max(0.01),
			distance: a.f("distance_reference") * s,
			max_distance: a.f("distance_max") * s,
			falloff: a.f("attenuation"),
			cone_inner: a.f("cone_angle_inner"),
			cone_outer: a.f("cone_angle_outer"),
			cone_volume: a.f("cone_volume_outer"),
			display_size: s,
			..Default::default()
		};
		if let Some(f) = a.ptr("sound") {
			x.path = f.file(&f.str("name")).display().to_string().replace('\\', "/");
			if f.ptr("packedfile").is_some() && !std::path::Path::new(&x.path).exists() {
				self.note(format!("{}: its sound is inside of the .blend; unpack it there to hear it here", o.id()));
			}
		}
		// when it plays is told by sound strips of the object
		let l: Vec<f32> = o.ptr("adt").into_iter().flat_map(|d| d.list("nla_tracks")).flat_map(|t| t.list("strips")).filter(|t| t.i("type") == 3 && !rna::yes(t, "NlaStrip", "mute")).map(|t| t.f("start")).collect();
		x.starts = l;
		x
	}
	pub fn font(&mut self, a: &At<'a>) -> Id<Font> {
		let k = a.address_of();
		if let Some(f) = self.fonts.get(&k) {
			return *f;
		}
		let p = a.file(&a.str("name"));
		let packed = a.ptr("packedfile").map(|p| p.raw("data").to_vec());
		let bytes = packed.or_else(|| std::fs::read(&p).ok());
		if bytes.is_none() {
			self.note(format!("the font {} was not found", p.display()));
		}
		let id = self.doc.fonts.add(Font { name: a.id(), path: p.display().to_string(), data: bytes.unwrap_or_default().into(), ..Default::default() });
		self.fonts.insert(k, id);
		id
	}
}

fn old_edges(l: &[At], edges: &mut Vec<[u32; 2]>, layers: &mut Vec<Layer>) {
	if l.is_empty() {
		return;
	}
	*edges = l.iter().map(|e| [e.i("v1") as u32, e.i("v2") as u32]).collect();
	let flag = |bit: i64| -> Vec<u8> { l.iter().map(|e| (e.i("flag") & bit != 0) as u8).collect() };
	for (n, v) in [(attr::SEAM, flag(1 << 2)), (attr::SHARP_EDGE, flag(1 << 9))] {
		if v.iter().any(|v| *v != 0) {
			layers.push(Layer { name: n.into(), domain: Domain::Edge, data: AttrData::Bool(v.into()) });
		}
	}
	for (n, f) in [(attr::CREASE, "crease"), (attr::BEVEL_EDGE, "bweight")] {
		if l[0].has(f) {
			let v: Vec<f32> = l.iter().map(|e| (e.i(f) as u8) as f32 / 255.0).collect();
			if v.iter().any(|v| *v != 0.0) {
				layers.push(Layer { name: n.into(), domain: Domain::Edge, data: AttrData::F32(v.into()) });
			}
		}
	}
}
fn old_faces(l: &[At], offsets: &mut Vec<u32>, layers: &mut Vec<Layer>) {
	if l.is_empty() {
		return;
	}
	*offsets = l.iter().map(|p| p.i("loopstart") as u32).collect();
	let e = l[l.len() - 1];
	offsets.push((e.i("loopstart") + e.i("totloop")) as u32);
	if l[0].has("flag") {
		let flat: Vec<u8> = l.iter().map(|p| (p.i("flag") & 1 == 0) as u8).collect();
		if flat.iter().any(|v| *v != 0) && !layers.iter().any(|l| l.name == attr::SHARP_FACE) {
			layers.push(Layer { name: attr::SHARP_FACE.into(), domain: Domain::Face, data: AttrData::Bool(flat.into()) });
		}
	}
	if l[0].has("mat_nr") {
		let v: Vec<i32> = l.iter().map(|p| p.i("mat_nr") as i32).collect();
		layers.push(Layer { name: attr::MATERIAL.into(), domain: Domain::Face, data: AttrData::I32(v.into()) });
	}
}
fn sharp_by_angle(m: &mut Mesh, angle: f32) {
	let mut first = vec![Vec3::NAN; m.edges.len()];
	let mut sharp = m.bools(attr::SHARP_EDGE).map_or_else(|| vec![0; m.edges.len()], |b| b.to_vec());
	let limit = angle.cos();
	for f in 0..m.faces() {
		let n = m.face_normal(f);
		for c in m.face_range(f) {
			let e = m.corner_edges[c] as usize;
			if first[e].is_nan() {
				first[e] = n;
			} else if first[e].dot(n) < limit {
				sharp[e] = 1;
			}
		}
	}
	if sharp.iter().any(|s| *s != 0) {
		m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool(sharp.into()));
	}
}

fn armature(a: &At, s: f32) -> Armature {
	let mut arm = Armature { name: a.id(), ..Default::default() };
	let mut todo: Vec<(At, String)> = a.list("bonebase").into_iter().rev().map(|b| (b, String::new())).collect();
	while let Some((b, parent)) = todo.pop() {
		let y = |p: &str| rna::yes(&b, "Bone", p);
		let name = b.str("name");
		let mut x = Bone {
			name: name.clone(),
			parent,
			// flags of the bone: connected is bit 4
			connected: b.i("flag") & 16 != 0,
			head: v3(&b, "arm_head") * s,
			tail: v3(&b, "arm_tail") * s,
			deform: y("use_deform"),
			inherit_rotation: y("use_inherit_rotation"),
			inherit_scale: match rna::word(&b, "Bone", "inherit_scale").as_str() { "" | "none_legacy" => "none".into(), w => w.into() },
			local_location: y("use_local_location"),
			envelope_distance: b.f("dist") * s,
			envelope_weight: b.f("weight"),
			head_radius: b.f("rad_head") * s,
			tail_radius: b.f("rad_tail") * s,
			segments: b.i("segments").clamp(1, 32) as i32,
			hidden: y("hide"),
			..Default::default()
		};
		// the roll is what is left after the shortest turn to the bone
		let m = b.floats::<16>("arm_mat").map_or(Mat4::IDENTITY, |m| Mat4::from_cols_array(&m));
		let left = Quat::from_mat4(&x.rest()).inverse() * Quat::from_mat4(&m).normalize();
		x.roll = 2.0 * left.y.atan2(left.w);
		arm.bones.push(x);
		todo.extend(b.list("childbase").into_iter().rev().map(|c| (c, name.clone())));
	}
	for c in a.pointers("collection_array", a.i("collection_array_num").max(0) as usize).into_iter().flatten().collect::<Vec<_>>().iter().chain(&a.list("collections")) {
		for m in c.list("bones") {
			if let Some(n) = m.ptr("bone").map(|b| b.str("name"))
				&& let Some(b) = arm.bones.iter_mut().find(|b| b.name == n && b.collection.is_empty())
			{
				b.collection = c.str("name");
			}
		}
	}
	arm.display = match a.i("drawtype") { 1 => "stick", 2 => "bbone", 3 => "envelope", 4 => "wire", _ => "octahedral" }.into();
	arm
}

fn light(a: &At, s: f32) -> Light {
	let y = |p: &str| rna::yes(a, "LightPOINT", p);
	let mut l = Light { name: a.id(), color: v3(a, "r"), radius: a.f("radius") * s, power: if a.has("energy_new") { a.f("energy_new") } else { a.f("energy") }, exposure: a.f("exposure"), cast_shadow: y("use_shadow"), soft_falloff: a.version() < 400 || y("use_soft_falloff"), ..Default::default() };
	if a.has("temperature") {
		(l.use_temperature, l.temperature) = (y("use_temperature"), a.f("temperature"));
	}
	if a.has("diff_fac") {
		(l.diffuse_factor, l.specular_factor, l.volume_factor) = (a.f("diff_fac"), a.f("spec_fac"), a.f("volume_fac"));
	}
	match rna::word(a, "LightPOINT", "type").as_str() {
		"sun" => {
			l.kind = LightKind::Sun;
			l.angle = a.f("sun_angle");
		}
		"spot" => {
			l.kind = LightKind::Spot;
			(l.spot_size, l.spot_blend) = (a.f("spotsize"), a.f("spotblend"));
			l.power *= s * s;
		}
		"area" => {
			l.kind = LightKind::Area;
			let shape = rna::word(a, "LightAREA", "shape");
			l.shape = if matches!(shape.as_str(), "disk" | "ellipse") { AreaShape::Disk } else { AreaShape::Rectangle };
			l.size_x = a.f("area_size") * s;
			l.size_y = if matches!(shape.as_str(), "rectangle" | "ellipse") { a.f("area_sizey") * s } else { l.size_x };
			l.spread = a.f("area_spread");
			l.power *= s * s;
		}
		_ => {
			l.kind = LightKind::Point;
			l.power *= s * s;
		}
	}
	// without "normalize" the size of a lamp makes it stronger
	if a.has("mode") && !y("normalize") {
		let r = a.f("radius");
		l.power *= match l.kind {
			LightKind::Area => a.f("area_size") * if l.size_y != l.size_x { a.f("area_sizey") } else { a.f("area_size") } * if l.shape == AreaShape::Disk { std::f32::consts::FRAC_PI_4 } else { 1.0 },
			LightKind::Sun => std::f32::consts::PI * (l.angle * 0.5).sin().powi(2),
			_ if r > 0.0 => 4.0 * std::f32::consts::PI * r * r,
			_ => 1.0,
		};
	}
	l
}

fn camera(a: &At, s: f32) -> Camera {
	let y = |p: &str| rna::yes(a, "Camera", p);
	let mut c = Camera { name: a.id(), lens: a.f("lens"), sensor_width: a.f("sensor_x"), sensor_height: a.f("sensor_y"), ortho_scale: a.f("ortho_scale") * s, shift: Vec2::new(a.f("shiftx"), a.f("shifty")), clip_start: a.f("clipsta") * s, clip_end: a.f("clipend") * s, fisheye_fov: a.f("fisheye_fov"), show_passepartout: y("show_passepartout"), passepartout_alpha: a.f("passepartalpha"), display_size: a.f("drawsize") * s, ..Default::default() };
	c.kind = match rna::word(a, "Camera", "type").as_str() { "ortho" => CameraKind::Orthographic, "pano" => CameraKind::Panoramic, _ => CameraKind::Perspective };
	c.pano = match rna::word(a, "Camera", "panorama_type").as_str() {
		"fisheye_equidistant" => PanoKind::FisheyeFull,
		"fisheye_equisolid" | "fisheye_lens_polynomial" => PanoKind::FisheyeLens,
		"mirrorball" => PanoKind::MirrorBall,
		_ => PanoKind::Equirectangular,
	};
	if c.kind == CameraKind::Panoramic && c.pano == PanoKind::FisheyeLens {
		c.lens = a.f("fisheye_lens").max(1.0);
	}
	c.sensor_fit = match rna::word(a, "Camera", "sensor_fit").as_str() { "horizontal" => SensorFit::Horizontal, "vertical" => SensorFit::Vertical, _ => SensorFit::Auto };
	let d = &mut c.dof;
	(d.enabled, d.distance, d.fstop, d.blades, d.rotation, d.ratio) = (rna::yes(a, "CameraDOFSettings", "use_dof"), a.f("dof.focus_distance") * s, a.f("dof.aperture_fstop"), a.i("dof.aperture_blades") as i32, a.f("dof.aperture_rotation"), a.f("dof.aperture_ratio").max(1e-3));
	d.object = Id::<Object>::NONE;
	c
}
