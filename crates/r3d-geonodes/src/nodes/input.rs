//! What a graph can look at: elements, objects, collections, the scene.
use super::*;
use glam::{Mat4, Vec3};
use r3d_core::defs::PropDef as P;
use r3d_core::{AttrData, Camera, Collection, DataKind, Domain, Image, attr};
use r3d_nodes::field::{Col, val_from};

/// A constant the graph holds itself.
fn constant(id: &str, label: &str, k: K, p: PropDef, out: &str) {
	reg(node(id, label, "input").props([p]).outputs([S::plain(out, k)]), |r, n| {
		let d = r.def(&n.kind).unwrap();
		let v = r.param(n, &d.props[0].name);
		r.out(n, &d.outputs[0].name, val_from(&v, d.outputs[0].kind));
		Ok(())
	});
}
fn frame(r: &Run) -> (f64, f64) {
	let s = r.doc.active_scene();
	(r.host.time(), s.fps.max(0.01))
}

pub(super) fn init() {
	constant("input_bool", "Boolean", K::Bool, P::new("value", false), "Boolean");
	constant("input_int", "Integer", K::Int, P::new("value", 0i64), "Integer");
	constant("input_vector", "Vector", K::Vector, P::new("value", [0.0f32; 3]), "Vector");
	constant("input_rotation", "Rotation", K::Rotation, P::new("value", [0.0f32; 3]).unit("angle"), "Rotation");
	constant("input_string", "String", K::String, P::new("value", ""), "String");
	constant("input_object", "Object", K::Object, P::reference("value", DataKind::Object), "Object");
	constant("input_collection", "Collection", K::Collection, P::reference("value", DataKind::Collection), "Collection");
	constant("input_material", "Material", K::Material, P::reference("value", DataKind::Material), "Material");
	constant("input_image", "Image", K::Image, P::reference("value", DataKind::Image), "Image");

	// ---- elements
	reg(node("input_position", "Position", "input").outputs([S::plain("Position", K::Vector)]), |r, n| {
		r.out(n, "Position", Field::position());
		Ok(())
	});
	reg(node("input_normal", "Normal", "input").outputs([S::plain("Normal", K::Vector), S::plain("True Normal", K::Vector)]), |r, n| {
		r.out(n, "Normal", Field::normal());
		let flat = field_on(Dom::Face, Field::normal());
		r.out(n, "True Normal", asks(Kind::Vec, "true normal", move |at| evaluate(at, &[&if at.on == On::Mesh(Domain::Corner) { flat.clone() } else { Field::normal() }]).pop()));
		Ok(())
	});
	reg(node("input_index", "Index", "input").outputs([S::int("Index", 0)]), |r, n| {
		r.out(n, "Index", Field::index());
		Ok(())
	});
	reg(node("input_id", "ID", "input").desc("The stored id, or the index").outputs([S::int("ID", 0)]), |r, n| {
		r.out(n, "ID", Field::named(Kind::Int, "id"));
		Ok(())
	});
	reg(node("input_radius", "Radius", "input").desc("Of curve and loose points").outputs([S::float("Radius", 1.0)]), |r, n| {
		r.out(n, "Radius", asks(Kind::Float, "radius", |at| at.stored("radius")));
		Ok(())
	});
	reg(node("input_shade_smooth", "Is Face Smooth", "mesh read").outputs([S::bool("Smooth", false)]), |r, n| {
		r.out(n, "Smooth", Field::named(Kind::Bool, attr::SHARP_FACE).map(|s: bool| !s));
		Ok(())
	});
	reg(node("input_edge_smooth", "Is Edge Smooth", "mesh read").outputs([S::bool("Smooth", false)]), |r, n| {
		r.out(n, "Smooth", Field::named(Kind::Bool, attr::SHARP_EDGE).map(|s: bool| !s));
		Ok(())
	});
	reg(node("input_material_index", "Material Index", "material").outputs([S::int("Material Index", 0)]), |r, n| {
		r.out(n, "Material Index", Field::named(Kind::Int, attr::MATERIAL));
		Ok(())
	});
	reg(
		node("named_attribute", "Named Attribute", "attribute")
			.desc("A stored attribute, vertex group, UV map or vertex colour")
			.props([types()])
			.inputs([S::new("Name", K::String, "")])
			.outputs([S::plain("Attribute", K::Any), S::bool("Exists", false)]),
		|r, n| {
			let (k, name) = (kind_of(r, n), r.text(n, "Name")?.to_string());
			let s = name.clone();
			r.out(n, "Attribute", attribute(k, &name));
			r.out(n, "Exists", asks(Kind::Bool, format!("has {name}"), move |a| Some(a.has(&s).into())));
			Ok(())
		},
	);

	// ---- tools
	reg(
		node("tool_selection", "Selection", "tool").desc("What is selected in the mesh, for groups that run as tools").outputs([S::bool("Selection", false), S::float("Float", 0.0).desc("How much, for soft selections"), S::bool("Exists", false)]),
		|r, n| {
			let name = |d: Domain| match d {
				Domain::Edge => attr::SEL_EDGE,
				Domain::Face => attr::SEL_FACE,
				_ => attr::SEL_VERT,
			};
			let s = asks(Kind::Bool, "selected", move |a| a.mesh().and_then(|m| a.stored(name(m.1))));
			r.out(n, "Float", s.to(Kind::Float));
			r.out(n, "Selection", s);
			r.out(n, "Exists", asks(Kind::Bool, "has a selection", |a| Some(a.mesh().is_some_and(|m| [attr::SEL_VERT, attr::SEL_EDGE, attr::SEL_FACE].iter().any(|k| m.0.attrs.contains_key(*k))).into())));
			Ok(())
		},
	);
	reg(
		node("set_selection", "Set Selection", "tool")
			.desc("Select vertices, edges or faces of the mesh a tool leaves behind; the other two follow")
			.props([PropDef::choice("domain", &["point", "edge", "face"])])
			.inputs([geo_in("Geometry"), S::bool("Selection", true)])
			.outputs([geo_in("Geometry")]),
		|r, n| {
			let (s, d) = (sel(r, n)?, dom(r, n));
			let g = each_mesh(r, n, "Geometry", move |_, g, m| {
				let from = match d {
					Dom::Edge => Domain::Edge,
					Dom::Face => Domain::Face,
					_ => Domain::Vertex,
				};
				let pick = eval::<bool>(&g.at(On::Mesh(from)), &s).buf(m.domain_len(from));
				let mut v = vec![false; m.verts()];
				match from {
					Domain::Edge => (0..m.edges.len()).filter(|i| pick[*i]).for_each(|i| m.edges[i].iter().for_each(|k| v[*k as usize] = true)),
					Domain::Face => (0..m.faces()).filter(|i| pick[*i]).for_each(|i| m.face_verts(i).iter().for_each(|k| v[*k as usize] = true)),
					_ => v.copy_from_slice(&pick),
				}
				let mut e = par(m.edges.len(), |i| m.edges[i].iter().all(|k| v[*k as usize]));
				if from == Domain::Edge {
					e = pick.to_vec();
				} else if from == Domain::Face {
					e = vec![false; m.edges.len()];
					(0..m.faces()).filter(|i| pick[*i]).for_each(|i| m.face_range(i).for_each(|c| e[m.corner_edges[c] as usize] = true));
				}
				let f = if from == Domain::Face { pick.to_vec() } else { par(m.faces(), |i| m.face_range(i).all(|c| e[m.corner_edges[c] as usize])) };
				let bytes = |l: Vec<bool>| AttrData::Bool(l.into_iter().map(u8::from).collect());
				let mut o = g.clone();
				o.mesh = Some(Arc::new(m.with(|x| {
					x.set_attr(attr::SEL_VERT, Domain::Vertex, bytes(v));
					x.set_attr(attr::SEL_EDGE, Domain::Edge, bytes(e));
					x.set_attr(attr::SEL_FACE, Domain::Face, bytes(f));
				})));
				Ok(o)
			})?;
			put(r, n, "Geometry", g);
			Ok(())
		},
	);

	// ---- scene
	reg(node("scene_time", "Scene Time", "scene").outputs([S::float("Seconds", 0.0), S::float("Frame", 0.0)]), |r, n| {
		let (f, fps) = frame(r);
		r.out(n, "Seconds", (f / fps) as f32);
		r.out(n, "Frame", f as f32);
		Ok(())
	});
	reg(node("is_viewport", "Is Viewport", "scene").outputs([S::bool("Is Viewport", true)]), |r, n| {
		r.out(n, "Is Viewport", !r.host.render());
		Ok(())
	});
	reg(node("cursor_3d", "3D Cursor", "scene").outputs([S::plain("Location", K::Vector), S::plain("Rotation", K::Rotation)]), |r, n| {
		let c = &r.doc.active_scene().cursor;
		let inv = r.host.world(r.host.object()).inverse();
		r.out(n, "Location", inv.transform_point3(c.location));
		r.out(n, "Rotation", split(inv).1 * r3d_nodes::field::euler(c.rotation));
		Ok(())
	});
	reg(node("self_object", "Self Object", "scene").outputs([S::plain("Self Object", K::Object)]), |r, n| {
		let o = r.host.object();
		r.out(n, "Self Object", if o == Id::NONE { Val::None } else { Val::Ref(o.into()) });
		Ok(())
	});
	reg(node("active_camera", "Active Camera", "scene").outputs([S::plain("Active Camera", K::Object)]), |r, n| {
		let c = camera_now(r);
		r.out(n, "Active Camera", c.map_or(Val::None, |c| Val::Ref(c.into())));
		Ok(())
	});
	reg(
		node("camera_info", "Camera Info", "scene").inputs([S::plain("Camera", K::Object)]).outputs([
			S::plain("Projection Matrix", K::Matrix).desc("From the space of the camera to the picture, -1 to 1"),
			S::plain("Location", K::Vector),
			S::plain("Rotation", K::Rotation),
			S::float("Focal Length", 50.0),
			S::vector("Sensor", [36.0, 24.0, 0.0]),
			S::vector("Shift", [0.0; 3]),
			S::float("Clip Start", 0.1),
			S::float("Clip End", 1000.0),
			S::float("Focus Distance", 10.0),
			S::bool("Is Orthographic", false),
			S::float("Orthographic Scale", 6.0),
		]),
		|r, n| {
			let Some(o) = r.reference::<Object>(n, "Camera")?.or_else(|| camera_now(r)) else {
				r.warn(n, "there is no camera");
				return Ok(());
			};
			let c = r.doc.objects.get(o).and_then(|o| o.data_id::<Camera>()).and_then(|c| r.doc.cameras.get(c)).ok_or_else(|| anyhow!("this object is no camera"))?;
			let m = r.host.world(r.host.object()).inverse() * r.host.world(o);
			let (t, q, _) = split(m);
			r.out(n, "Location", t);
			r.out(n, "Rotation", q);
			let p = r.doc.active_scene();
			let aspect = p.render.width.max(1) as f32 / p.render.height.max(1) as f32;
			r.out(n, "Projection Matrix", projection(c, aspect));
			r.out(n, "Focal Length", c.lens);
			r.out(n, "Sensor", Vec3::new(c.sensor_width, c.sensor_height, 0.0));
			r.out(n, "Shift", c.shift.extend(0.0));
			r.out(n, "Clip Start", c.clip_start);
			r.out(n, "Clip End", c.clip_end);
			r.out(n, "Focus Distance", c.dof.distance);
			r.out(n, "Is Orthographic", c.kind == r3d_core::CameraKind::Orthographic);
			r.out(n, "Orthographic Scale", c.ortho_scale);
			Ok(())
		},
	);
	reg(
		node("geo_object_info", "Object Info", "scene")
			.desc("Another object: where it is and what it is made of after its own modifiers")
			.props([PropDef::choice("space", &["original", "relative"]).desc("relative: as seen from the object that is being made")])
			.inputs([S::plain("Object", K::Object), S::bool("As Instance", false).desc("One instance of the object instead of a copy of its geometry: saves memory and keeps its materials")])
			.outputs([S::plain("Transform", K::Matrix), S::vector("Location", [0.0; 3]), S::plain("Rotation", K::Rotation), S::vector("Scale", [1.0; 3]), geo_in("Geometry")]),
		|r, n| {
			let Some(o) = r.reference::<Object>(n, "Object")? else {
				put(r, n, "Geometry", Geo::default());
				r.out(n, "Transform", Mat4::IDENTITY);
				r.out(n, "Scale", Vec3::ONE);
				return Ok(());
			};
			let relative = r.ps(n, "space") == "relative";
			let w = r.host.world(o);
			let m = if relative { r.host.world(r.host.object()).inverse() * w } else { w };
			let (t, q, s) = split(m);
			r.out(n, "Transform", m);
			r.out(n, "Location", t);
			r.out(n, "Rotation", q);
			r.out(n, "Scale", s);
			if r.used(n, "Geometry") {
				if o == r.host.object() {
					return Err(anyhow!("an object cannot be made of its own result; use the group input"));
				}
				let place = if relative { m } else { Mat4::IDENTITY };
				let g = if r.one::<bool>(n, "As Instance")? {
					Instances::one(Source::Object(o), place).into()
				} else {
					look(r.host)(o).map(|g| g.transform(place)).unwrap_or_default()
				};
				put(r, n, "Geometry", g);
			}
			Ok(())
		},
	);
	reg(
		node("collection_info", "Collection Info", "scene")
			.desc("The objects of a collection as instances")
			.props([PropDef::choice("space", &["original", "relative"])])
			.inputs([S::plain("Collection", K::Collection), S::bool("Separate Children", false).desc("One instance per object, to pick from"), S::bool("Reset Children", false).desc("Put every object at the origin")])
			.outputs([geo_in("Instances")]),
		|r, n| {
			let Some(c) = r.reference::<Collection>(n, "Collection")? else {
				put(r, n, "Instances", Geo::default());
				return Ok(());
			};
			let relative = r.ps(n, "space") == "relative";
			let (apart, reset) = (r.one::<bool>(n, "Separate Children")?, r.one::<bool>(n, "Reset Children")?);
			let me = r.host.object();
			let base = if relative { r.host.world(me).inverse() } else { Mat4::IDENTITY };
			let col = r.doc.collections.get(c).ok_or_else(|| anyhow!("the collection is gone"))?;
			let shown = |o: Id<Object>| o != me && r.doc.objects.get(o).is_some_and(|x| if r.host.render() { !x.hide_render } else { !x.hide_viewport });
			let of = |l: Vec<Id<Object>>| Instances { index: (0..l.len() as u32).collect(), matrix: l.iter().map(|o| if reset { Mat4::IDENTITY } else { base * r.host.world(*o) }).collect(), what: l.into_iter().map(Source::Object).collect(), ..Default::default() };
			// a collection as one thing, with everything in it
			let whole = |c: Id<Collection>| -> Instances {
				let mut seen = std::collections::HashSet::new();
				let mut i = of(r.doc.collection_tree(c).into_iter().flat_map(|k| r.doc.collections.get(k).unwrap().objects.clone()).filter(|o| shown(*o) && seen.insert(o.idx)).collect());
				// counted by twos as in .blend files, which decides the random numbers of the copies
				i.attrs.insert(crate::geo::COPY.into(), Col::Int(par(i.len(), |k| 2 * k as i32).into()));
				i
			};
			if apart {
				let l: Vec<Id<Object>> = col.objects.iter().copied().filter(|o| *o != me && r.doc.objects.get(*o).is_some()).collect();
				let mut names: Vec<String> = l.iter().map(|o| r.doc.objects.get(*o).unwrap().name.clone()).collect();
				let mut all = of(l);
				for k in &col.children {
					let i = whole(*k);
					if !i.is_empty() {
						names.push(r.doc.collections.get(*k).unwrap().name.clone());
						all = join_instances(&[Piece { what: Arc::new(all), matrix: None, from: None }, Piece { what: Arc::new(Instances::one(Source::Geo(Arc::new(i.into())), Mat4::IDENTITY)), matrix: None, from: None }]);
					}
				}
				// in the order of their names, so that numbers stay when the collection is sorted
				let mut order: Vec<u32> = (0..all.len() as u32).collect();
				order.sort_by(|a, b| names[*a as usize].cmp(&names[*b as usize]));
				let all = all.gather(&order);
				put(r, n, "Instances", all);
			} else {
				let all = whole(c);
				put(r, n, "Instances", if all.is_empty() { Geo::default() } else { Instances::one(Source::Geo(Arc::new(all.into())), Mat4::IDENTITY).into() });
			}
			Ok(())
		},
	);
	reg(
		node("image_info", "Image Info", "scene").inputs([S::plain("Image", K::Image), S::int("Frame", 0)]).outputs([S::int("Width", 0), S::int("Height", 0), S::bool("Has Alpha", false), S::int("Frame Count", 1), S::float("FPS", 0.0).desc("Pictures per second of a film")]),
		|r, n| {
			let Some(i) = r.reference::<Image>(n, "Image")?.and_then(|i| r.doc.images.get(i)) else {
				r.warn(n, "no image is chosen");
				return Ok(());
			};
			r.out(n, "Width", i.width);
			r.out(n, "Height", i.height);
			r.out(n, "Frame Count", i.frame_count.max(1));
			let alpha = match &i.pixels {
				r3d_core::Pixels::U8(b) => b.as_chunks::<4>().0.iter().any(|p| p[3] < 255),
				r3d_core::Pixels::F32(b) => b.as_chunks::<4>().0.iter().any(|p| p[3] < 1.0),
				_ => false,
			};
			r.out(n, "Has Alpha", alpha);
			Ok(())
		},
	);
	reg(node("material_selection", "Material Selection", "material").desc("Faces that use a material").inputs([S::plain("Material", K::Material)]).outputs([S::bool("Selection", false)]), |r, n| {
		let m = r.reference::<r3d_core::Material>(n, "Material")?;
		let me = r.host.object();
		let own: Vec<_> = r.doc.objects.get(me).map(|o| (0..o.material_slots.len().max(8)).map(|i| r.doc.material_in(o, i)).collect()).unwrap_or_default();
		r.out(
			n,
			"Selection",
			of_mesh(Kind::Bool, format!("uses {m:?}"), Domain::Face, move |s| {
				let yes: Vec<bool> = (0..s.mesh.materials.len().max(own.len()).max(1)).map(|i| m.is_some() && s.mesh.materials.get(i).copied().filter(|x| *x != Id::NONE).or_else(|| own.get(i).copied().flatten()) == m).collect();
				Col::Bool(par(s.faces(), |f| yes.get(s.material_of(f)).copied().unwrap_or(false)).into()).into_arr()
			}),
		);
		Ok(())
	});
}
trait IntoArr {
	fn into_arr(self) -> Arr;
}
impl IntoArr for Col {
	fn into_arr(self) -> Arr {
		Arr::Many(self)
	}
}
/// The camera of the scene at this time.
/// What OpenGL calls a projection.
fn projection(c: &Camera, aspect: f32) -> Mat4 {
	let across = match c.sensor_fit {
		r3d_core::SensorFit::Auto => aspect >= 1.0,
		r3d_core::SensorFit::Horizontal => true,
		r3d_core::SensorFit::Vertical => false,
	};
	let size = if c.sensor_fit == r3d_core::SensorFit::Vertical { c.sensor_height } else { c.sensor_width };
	let flat = c.kind == r3d_core::CameraKind::Orthographic;
	let k = if flat { 2.0 / c.ortho_scale } else { 2.0 * c.lens / size };
	let (x, y) = if across { (k, k * aspect) } else { (k / aspect, k) };
	// a shift is a share of the longer side
	let (sx, sy) = if across { (2.0 * c.shift.x, 2.0 * c.shift.y * aspect) } else { (2.0 * c.shift.x / aspect, 2.0 * c.shift.y) };
	let (n, f) = (c.clip_start, c.clip_end);
	let d = f - n;
	Mat4::from_cols_array_2d(&if flat {
		[[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, -2.0 / d, 0.0], [-sx, -sy, -(f + n) / d, 1.0]]
	} else {
		[[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [sx, sy, -(f + n) / d, -1.0], [0.0, 0.0, -2.0 * f * n / d, 0.0]]
	})
}
fn camera_now(r: &Run) -> Option<Id<Object>> {
	let (s, t) = (r.doc.active_scene(), r.host.time());
	let m = s.markers.iter().filter(|m| m.camera != Id::NONE && m.frame <= t).max_by(|a, b| a.frame.total_cmp(&b.frame));
	m.map(|m| m.camera).filter(|c| r.doc.objects.get(*c).is_some()).or(Some(s.camera)).filter(|c| r.doc.objects.get(*c).is_some())
}
