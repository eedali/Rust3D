//! Meshes to other things, shading, and work handed to modifiers.
use super::*;
use crate::spline::Curves;
use glam::{Mat4, Vec3};
use r3d_core::{Domain, PropMap, Value, attr};
use r3d_nodes::field::{Col, picked};

/// Chains of edges as curves: vertices with exactly two of the edges are passed, all others end a curve.
pub(super) fn chains(m: &Shape, pick: &[bool]) -> (Vec<Vec<u32>>, Vec<bool>) {
	let edges: Vec<u32> = (0..m.edges.len() as u32).filter(|e| pick[*e as usize]).collect();
	let at = Csr::new(m.verts(), || edges.iter().flat_map(|e| m.edges[*e as usize].map(|v| (v, *e))));
	let mut used = vec![false; m.edges.len()];
	let (mut out, mut closed) = (Vec::new(), Vec::new());
	let walk = |start: u32, first: u32, used: &mut Vec<bool>| {
		let (mut v, mut e, mut line) = (start, first, vec![start]);
		loop {
			used[e as usize] = true;
			let [a, b] = m.edges[e as usize];
			v = if a == v { b } else { a };
			if v == start {
				return (line, true);
			}
			line.push(v);
			let row = at.row(v as usize);
			match row.iter().find(|x| !used[**x as usize]) {
				Some(x) if row.len() == 2 => e = *x,
				_ => return (line, false),
			}
		}
	};
	for ends in [true, false] {
		for v in 0..m.verts() as u32 {
			let row = at.row(v as usize);
			if row.is_empty() || (ends && row.len() == 2) {
				continue;
			}
			for e in row {
				if !used[*e as usize] {
					let (l, c) = walk(v, *e, &mut used);
					out.push(l);
					closed.push(c);
				}
			}
		}
	}
	(out, closed)
}
/// Curves through vertices of a mesh, which hand on their attributes.
pub(super) fn curves_through(m: &Shape, lines: &[Vec<u32>], closed: &[bool]) -> Curves {
	let map: Vec<u32> = lines.iter().flatten().copied().collect();
	let mut c = Curves::new(r3d_nodes::field::gather(&m.positions, &map), offsets(lines.iter().map(|l| l.len() as u32)));
	c.point = m.attrs.iter().filter(|a| a.1.domain == Domain::Vertex && !a.0.starts_with('.')).map(|(k, a)| (k.clone(), col_of(&a.data).gather(&map))).collect();
	if closed.iter().any(|c| *c) {
		c.curve.insert("cyclic".into(), Col::Bool(closed.to_vec().into()));
	}
	c.materials = m.mesh.materials.clone();
	c
}
/// Run a modifier of the program on a geometry. None when nobody registered it.
fn hand_over(r: &mut Run, kind: &str, g: &Geo, params: PropMap) -> Option<Result<Geo>> {
	let def = defs::def(DefKind::Modifier, kind)?;
	let h = r.host;
	let base = crate::modifier::to_geometry(g, &[], true);
	let world = |o| h.world(o);
	let geometry = |o| look(h)(o).map(|g| Arc::new(crate::modifier::to_geometry(&g, &[], true)));
	let c = r3d_geom::ModCtx { doc: r.doc, object: h.object(), time: h.time(), render: h.render(), params: &params, def, world: &world, geometry: &geometry };
	Some(r3d_geom::modifier::run(kind, &c, base).map(|g| crate::modifier::from_geometry(&g, None)))
}
fn first_known(kinds: &[&'static str]) -> Option<&'static str> {
	kinds.iter().copied().find(|k| defs::def(DefKind::Modifier, k).is_some())
}

pub(super) fn init() {
	reg(
		node("set_shade_smooth", "Set Shade Smooth", "mesh").props([PropDef::choice("domain", &["face", "edge"])]).inputs([geo_in("Geometry"), selection(), S::bool("Shade Smooth", true)]).outputs([geo_in("Geometry")]),
		|r, n| {
			let (s, v) = (sel(r, n)?, r.field(n, "Shade Smooth", Kind::Bool)?);
			let edge = r.ps(n, "domain") == "edge";
			let (on, name) = if edge { (Domain::Edge, attr::SHARP_EDGE) } else { (Domain::Face, attr::SHARP_FACE) };
			let f = Field::select(&s, &Field::named(Kind::Bool, name), &v.map(|v: bool| !v));
			let g = each_mesh(r, n, "Geometry", |_, g, _| {
				let v = evaluate(&g.at(On::Mesh(on)), &[&f]).pop().unwrap();
				let n = g.mesh.as_ref().unwrap().domain_len(on);
				let mut o = g.clone();
				if v == Arr::from(false) {
					let m = g.mesh.as_ref().unwrap();
					o.mesh = Some(Arc::new(m.with(|m| {
						m.attrs.remove(name);
						m.attrs.remove(attr::NORMAL);
					})));
					return Ok(o);
				}
				Ok(o.store(On::Mesh(on), name, v.col(n)))
			})?;
			put(r, n, "Geometry", g);
			Ok(())
		},
	);
	reg(
		node("smooth_by_angle", "Smooth by Angle", "mesh").desc("Smooth shading that keeps edges sharper than an angle").inputs([geo_in("Mesh"), S::float("Angle", 30f64.to_radians()).range(0.0, std::f64::consts::PI)]).outputs([geo_in("Mesh")]),
		|r, n| {
			let a = r.one::<f32>(n, "Angle")?;
			let g = each_mesh(r, n, "Mesh", |_, g, m| {
				let mut o = m.mesh.clone();
				r3d_geom::normals::smooth_by_angle(&mut o, a, false);
				Ok(Geo { mesh: Some(Arc::new(o.into())), ..g.clone() })
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(
		node("set_mesh_normal", "Set Mesh Normal", "mesh")
			.desc("Shading normals of your own; without a value they are forgotten")
			.props([
				PropDef::choice("mode", &["free", "sharpness", "tangent_space"]).desc("Normals as they are, only what is sharp, or normals that turn along when the mesh is bent later"),
				PropDef::choice("domain", &["corner", "point", "face"]).show_if("mode=free|tangent_space"),
			])
			.inputs([
				geo_in("Mesh"),
				implied("Custom Normal", K::Vector).show_if("mode=free|tangent_space"),
				S::bool("Remove Custom", true).show_if("mode=sharpness"),
				S::bool("Edge Sharpness", false).show_if("mode=sharpness"),
				S::bool("Face Sharpness", false).show_if("mode=sharpness"),
			])
			.outputs([geo_in("Mesh")]),
		|r, n| {
			if r.ps(n, "mode") == "sharpness" {
				let (clean, e, f) = (r.one::<bool>(n, "Remove Custom")?, r.field(n, "Edge Sharpness", Kind::Bool)?, r.field(n, "Face Sharpness", Kind::Bool)?);
				let g = each_mesh(r, n, "Mesh", |_, g, m| {
					let mut o = g.clone();
					for (d, name, f) in [(Domain::Edge, attr::SHARP_EDGE, &e), (Domain::Face, attr::SHARP_FACE, &f)] {
						o = o.store(On::Mesh(d), name, Col::Bool(vals::<bool>(&g.at(On::Mesh(d)), f)));
					}
					if clean && m.attrs.contains_key(attr::NORMAL) {
						o.mesh = o.mesh.map(|m| Arc::new(m.with(|m| drop(m.attrs.remove(attr::NORMAL)))));
					}
					Ok(o)
				})?;
				put(r, n, "Mesh", g);
				return Ok(());
			}
			let on = match r.ps(n, "domain").as_str() {
				"point" => Domain::Vertex,
				"face" => Domain::Face,
				_ => Domain::Corner,
			};
			let v = match r.input(n, "Custom Normal")? {
				Val::Field(f) => Some(f.to(Kind::Vec).map(|v: Vec3| v.normalize_or(Vec3::Z))),
				_ => None,
			};
			let g = each_mesh(r, n, "Mesh", |_, g, m| {
				let mut o = g.clone();
				o.mesh = Some(Arc::new(match &v {
					Some(f) => {
						let c = adapt(m, &Col::Vec(vals::<Vec3>(&g.at(On::Mesh(on)), f)), on, Domain::Corner);
						m.with(|m| m.set_attr(attr::NORMAL, Domain::Corner, data_of(&c).unwrap()))
					}
					None => m.with(|m| {
						m.attrs.remove(attr::NORMAL);
					}),
				}));
				Ok(o)
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(node("mesh_to_curve", "Mesh to Curve", "mesh").desc("Edges as curves; they end where more than two edges meet").props([PropDef::choice("mode", &["edges", "faces"])]).inputs([geo_in("Mesh"), selection()]).outputs([geo_in("Curve")]), |r, n| {
		let s = sel(r, n)?;
		let faces = r.ps(n, "mode") == "faces";
		let g = out_of_mesh(r, n, "Mesh", |_, g, m| {
			let c = if faces {
				let l: Vec<Vec<u32>> = picked(&g.at(On::Mesh(Domain::Face)), &s).iter().map(|f| m.face_verts(*f as usize).to_vec()).collect();
				let c = vec![true; l.len()];
				curves_through(m, &l, &c)
			} else {
				let (l, c) = chains(m, &vals::<bool>(&g.at(On::Mesh(Domain::Edge)), &s));
				curves_through(m, &l, &c)
			};
			Ok(Geo { curves: (c.curves() > 0).then(|| Arc::new(c)), ..Default::default() })
		})?;
		put(r, n, "Curve", g);
		Ok(())
	});
	reg(
		node("mesh_to_points", "Mesh to Points", "mesh")
			.props([PropDef::choice("mode", &["vertices", "edges", "faces", "corners"])])
			.inputs([geo_in("Mesh"), selection(), implied("Position", K::Vector), S::float("Radius", 0.05).min(0.0)])
			.outputs([geo_in("Points")]),
		|r, n| {
			let on = match r.ps(n, "mode").as_str() {
				"edges" => Domain::Edge,
				"faces" => Domain::Face,
				"corners" => Domain::Corner,
				_ => Domain::Vertex,
			};
			let (s, p, k) = (sel(r, n)?, r.field_or(n, "Position", Field::position, Kind::Vec)?, r.field(n, "Radius", Kind::Float)?);
			let g = each_mesh(r, n, "Mesh", |_, g, m| {
				let at = g.at(On::Mesh(on));
				let v = evaluate(&at, &[&p, &k]);
				let len = m.domain_len(on);
				let mut o = Points { positions: v[0].typed::<Vec3>().buf(len), materials: m.mesh.materials.clone(), ..Default::default() };
				for (k, a) in m.attrs.iter().filter(|a| !a.0.starts_with('.') && *a.0 != attr::NORMAL) {
					o.attrs.insert(k.clone(), adapt(m, &col_of(&a.data), a.domain, on));
				}
				o.attrs.insert("radius".into(), v[1].to(Kind::Float).col(len));
				let l = picked(&at, &s);
				let o = if l.len() == len { o } else { o.gather(&l) };
				Ok(Geo { mesh: None, points: (!o.is_empty()).then(|| Arc::new(o)), ..g.clone() })
			})?;
			put(r, n, "Points", g);
			Ok(())
		},
	);
	reg(
		node("subdivision_surface", "Subdivision Surface", "mesh")
			.desc("Catmull-Clark subdivision")
			.props([PropDef::choice("uv_smooth", &["preserve_boundaries", "none", "preserve_corners", "smooth_all"]), PropDef::choice("boundary_smooth", &["all", "preserve_corners"])])
			.inputs([geo_in("Mesh"), S::int("Level", 1).range(0.0, 11.0), S::factor("Edge Crease", 0.0), S::factor("Vertex Crease", 0.0), S::bool("Limit Surface", true)])
			.outputs([geo_in("Mesh")]),
		|r, n| {
			let level = r.one::<i32>(n, "Level")?.clamp(0, 11);
			let (crease, tips) = (r.field(n, "Edge Crease", Kind::Float)?, r.field(n, "Vertex Crease", Kind::Float)?);
			let more = [("uv_smooth", Value::Str(r.ps(n, "uv_smooth"))), ("boundary_smooth", Value::Str(r.ps(n, "boundary_smooth"))), ("use_limit_surface", Value::Bool(r.one::<bool>(n, "Limit Surface")?))];
			let kind = first_known(&["subdivision", "subsurf", "subdivision_surface"]);
			if kind.is_none() && level > 0 {
				r.warn(n, "the Subdivision modifier is not part of this program; the mesh stays as it is");
			}
			let g = each_mesh(r, n, "Mesh", |r, g, m| {
				let Some(kind) = kind.filter(|_| level > 0) else { return Ok(g.clone()) };
				limit(m.corners() as f64 * 4f64.powi(level - 1), 2e8, "faces")?;
				let mut me = Geo { mesh: g.mesh.clone(), ..Default::default() };
				if crease.fixed_as::<f32>() != Some(0.0) {
					let c = vals::<f32>(&g.at(On::Mesh(Domain::Edge)), &crease);
					me = me.store(On::Mesh(Domain::Edge), attr::CREASE, Col::Float(c));
				}
				if tips.fixed_as::<f32>() != Some(0.0) {
					me = me.store(On::Mesh(Domain::Vertex), attr::CREASE_VERT, Col::Float(vals::<f32>(&g.at(On::Mesh(Domain::Vertex)), &tips)));
				}
				let d = defs::def(DefKind::Modifier, kind).unwrap();
				let mut p = d.defaults();
				p.extend(more.iter().filter(|x| d.prop(x.0).is_some()).map(|x| (x.0.to_string(), x.1.clone())));
				for k in ["levels", "level", "render_levels", "viewport_levels"] {
					if d.prop(k).is_some() {
						p.insert(k.into(), Value::Int(level as i64));
					}
				}
				Ok(Geo { mesh: hand_over(r, kind, &me, p).unwrap()?.mesh, ..g.clone() })
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(
		node("mesh_boolean", "Mesh Boolean", "mesh")
			.props([PropDef::choice("operation", &["difference", "union", "intersect"])])
			.inputs([geo_in("Mesh 1").desc("What is cut, for a difference"), geo_in("Mesh 2").many()])
			.outputs([geo_in("Mesh"), S::plain("Intersecting Edges", K::Bool).desc("Where the surfaces were cut")]),
		|r, n| {
			let op = r.ps(n, "operation");
			let mut a = realize_all(&geo(r, n, "Mesh 1")?, &look(r.host));
			let mut others: Vec<Geo> = r.inputs(n, "Mesh 2")?.iter().filter_map(geo_of).map(|g| realize_all(&g, &look(r.host))).filter(|g| g.mesh.is_some()).collect();
			// every face remembers which mesh it is from
			let tag = r.used(n, "Intersecting Edges").then(|| secret(r, n, "from"));
			if let Some(t) = &tag {
				for (k, g) in std::iter::once(&mut a).chain(&mut others).enumerate() {
					let len = g.mesh.as_ref().map_or(0, |m| m.faces());
					*g = g.store(On::Mesh(Domain::Face), t, Col::Int(vec![k as i32; len].into()));
				}
			}
			let mut now = a;
			if now.mesh.is_none() && op != "difference" && !others.is_empty() {
				now = others.remove(0);
			}
			let Some(d) = defs::def(DefKind::Modifier, "boolean") else {
				r.warn(n, "the Boolean modifier is not part of this program; the meshes are only joined");
				others.insert(0, now);
				put(r, n, "Mesh", if op == "difference" { others.swap_remove(0) } else { join(&others) });
				return Ok(());
			};
			// the modifier cuts with an object, so one that does not exist stands for the geometry at hand
			struct With<'a> {
				real: &'a dyn Host,
				other: Id<Object>,
				geo: Geo,
			}
			impl Host for With<'_> {
				fn object(&self) -> Id<Object> {
					self.real.object()
				}
				fn time(&self) -> f64 {
					self.real.time()
				}
				fn render(&self) -> bool {
					self.real.render()
				}
				fn world(&self, o: Id<Object>) -> Mat4 {
					self.real.world(if o == self.other { self.real.object() } else { o })
				}
				fn geometry(&self, o: Id<Object>) -> Option<Val> {
					if o == self.other { Some(val_of(self.geo.clone())) } else { self.real.geometry(o) }
				}
			}
			let mut doc = r.doc.clone();
			let stand_in = doc.add(Object { name: "Operand".into(), data: r.doc.objects.get(r.host.object()).and_then(|o| o.data), ..Default::default() });
			let real = r.host;
			for o in others {
				let h = With { real, other: stand_in, geo: o };
				let mut p = d.defaults();
				p.insert("operation".into(), op.as_str().into());
				p.insert("object".into(), Value::Ref(stand_in.into()));
				let world = |o| h.world(o);
				let geometry = |o| look(&h)(o).map(|g| Arc::new(crate::modifier::to_geometry(&g, &[], true)));
				let c = r3d_geom::ModCtx { doc: &doc, object: real.object(), time: real.time(), render: real.render(), params: &p, def: d.clone(), world: &world, geometry: &geometry };
				now = crate::modifier::from_geometry(&r3d_geom::modifier::run("boolean", &c, crate::modifier::to_geometry(&now, &[], true))?, None);
			}
			if let (Some(t), Some(m)) = (tag, now.mesh.clone()) {
				let from = m.attrs.get(&t).map(|a| whole(&a.data)).unwrap_or_default();
				let mut side = vec![(i32::MAX, i32::MIN); m.edges.len()];
				for f in (0..m.faces()).filter(|f| *f < from.len()) {
					for e in m.face_range(f).map(|c| m.corner_edges[c] as usize) {
						side[e] = (side[e].0.min(from[f]), side[e].1.max(from[f]));
					}
				}
				let name = secret(r, n, "cut");
				now = now.store(On::Mesh(Domain::Edge), &name, Col::Bool(side.iter().map(|s| s.0 < s.1).collect()));
				now.mesh = now.mesh.map(|m| Arc::new(m.with(|m| drop(m.attrs.remove(&t)))));
				r.out(n, "Intersecting Edges", attribute(Kind::Bool, &name));
			}
			put(r, n, "Mesh", now);
			Ok(())
		},
	);
}
