//! What elements carry: normals, seams, creases, materials, groups, hiding; and measuring.
use super::{Elem, edit, edit_flat, in_edit_mode, select, select_mode, some, v3};
use crate::normals;
use crate::topo::Topo;
use anyhow::{Result, bail};
use glam::{Mat3, Vec3};
use r3d_core::{AttrData, Domain, Drag, NoParams, ReflectEnum, Registry, attr, newell};
use serde_json::{Value as Json, json};

pub fn axis(s: &str) -> Result<usize> {
	match s {
		"x" | "X" => Ok(0),
		"y" | "Y" => Ok(1),
		"z" | "Z" => Ok(2),
		_ => bail!("the axis is x, y or z, not '{s}'"),
	}
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SetNormal {
	/// All look where their face looks
	#[default]
	Faces,
	/// Along `vector`, in world space
	Direction,
	/// Away from the point `vector`
	Point,
	/// The mean of all corners at a vertex
	Average,
	/// Softened between neighbours
	Smooth,
	/// Weighted by face area
	Weighted,
	/// Back to computed normals
	Clear,
}
params! {
	pub struct Recalc {
		/// Look inwards
		inside: bool,
	}
	pub struct Normals {
		/// Where the corners look
		kind: SetNormal,
		/// Direction or point for these kinds, in world space
		vector: [f32; 3] = [0.0, 0.0, 1.0],
		/// 1 = fully
		factor: f32 = 1.0,
	}
	pub struct Mark {
		/// Take the mark away
		clear: bool,
	}
	pub struct Value {
		/// 0 to 1
		value: f32 = 1.0,
	}
	pub struct Slot {
		/// Material slot; default: the active one of the object
		slot: Option<u32>,
	}
	pub struct Hide {
		/// Hide what is not selected instead
		unselected: bool,
	}
	pub struct Reveal {
		/// Select what appears
		select: bool = true,
	}
	pub struct Group {
		/// Name of the vertex group; default: the active one
		name: String,
		/// Weight, 0 to 1
		weight: f32 = 1.0,
		/// set, add or subtract
		mode: String = "set".into(),
	}
	pub struct Measure {
		/// Only the selection
		selected: bool,
	}
}

/// Let connected faces agree about their outside and look away from what they enclose.
pub fn recalc(t: &mut Topo, faces: &[u32], inside: bool) -> usize {
	let mut state = vec![0u8; t.len(Domain::Face)];
	faces.iter().for_each(|&f| state[f as usize] = 1);
	let mut flip = Vec::new();
	for &s in faces {
		if state[s as usize] != 1 {
			continue;
		}
		// 2 = as it is, 3 = turned
		state[s as usize] = 2;
		let mut part = vec![s];
		let mut i = 0;
		while i < part.len() {
			let f = part[i];
			i += 1;
			for c in t.corners(f) {
				let Some((a, b)) = t.pair(t.ce[c as usize]) else { continue };
				let o = if a == c { b } else { a };
				let g = t.cf[o as usize];
				if state[g as usize] == 1 {
					let against = t.cv[o as usize] == t.cv[c as usize];
					state[g as usize] = if against { 5 - state[f as usize] } else { state[f as usize] };
					part.push(g);
				}
			}
		}
		// signed volume about the middle; a sheet is measured the same way
		let (mut mid, mut all) = (glam::DVec3::ZERO, 0.0);
		let info: Vec<(glam::DVec3, glam::DVec3, bool)> = part.iter().map(|&f| (t.face_center(f).as_dvec3(), newell(t.face_verts(f).iter().map(|&v| t.co[v as usize])).as_dvec3(), state[f as usize] == 3)).collect();
		for (c, n, _) in &info {
			mid += *c * n.length();
			all += n.length();
		}
		let mid = mid / all.max(1e-300);
		let mut v: f64 = info.iter().map(|(c, n, turned)| (*c - mid).dot(*n) * if *turned { -1.0 } else { 1.0 }).sum();
		if v.abs() < all * all.sqrt() * 1e-7 {
			// flat: the side most faces show already
			v = info.iter().map(|(_, n, turned)| n.length() * if *turned { -1.0 } else { 1.0 }).sum();
		}
		let turn = (v < 0.0) != inside;
		flip.extend(part.iter().copied().filter(|&f| (state[f as usize] == 3) != turn));
	}
	flip.iter().for_each(|&f| t.flip_face(f));
	t.drop_normals(flip.iter().copied());
	flip.len()
}

fn set_normals(m: &mut r3d_core::Mesh, c: &super::Ctx, a: &Normals) -> Result<Json> {
	if a.kind == SetNormal::Clear {
		m.attrs.remove(attr::NORMAL);
		return Ok(Json::Null);
	}
	let sel = m.bools(attr::SEL_VERT).map(|b| b.to_vec()).unwrap_or_default();
	if !sel.iter().any(|x| *x != 0) {
		bail!("select at least one vertex");
	}
	let fsel = m.bools(attr::SEL_FACE).map(|b| b.to_vec()).filter(|b| b.iter().any(|x| *x != 0));
	let mut n = match m.vec3s(attr::NORMAL) {
		Some(n) => n.to_vec(),
		None => normals::corner_normals(m).unwrap_or_else(|| (0..m.faces()).flat_map(|f| vec![m.face_normal(f); m.face_range(f).len()]).collect()),
	};
	let inv = c.world.inverse();
	let to_local = |v: Vec3| (Mat3::from_mat4(c.world).transpose() * v).normalize_or(Vec3::Z);
	let mut mean = vec![Vec3::ZERO; m.verts()];
	if matches!(a.kind, SetNormal::Average | SetNormal::Weighted | SetNormal::Smooth) {
		for f in 0..m.faces() {
			let w = newell(m.face_verts(f).iter().map(|&v| m.positions[v as usize]));
			for c in m.face_range(f) {
				mean[m.corner_verts[c] as usize] += if a.kind == SetNormal::Weighted { w } else { n[c] };
			}
		}
	}
	if a.kind == SetNormal::Smooth {
		let old = mean.clone();
		for e in m.edges.iter() {
			mean[e[0] as usize] += old[e[1] as usize];
			mean[e[1] as usize] += old[e[0] as usize];
		}
	}
	let mut k = 0;
	for f in 0..m.faces() {
		if fsel.as_ref().is_some_and(|b| b[f] == 0) {
			continue;
		}
		for c in m.face_range(f) {
			let v = m.corner_verts[c] as usize;
			if sel[v] == 0 {
				continue;
			}
			let want = match a.kind {
				SetNormal::Direction => to_local(v3(a.vector)),
				SetNormal::Point => (m.positions[v] - inv.transform_point3(v3(a.vector))).normalize_or(Vec3::Z),
				SetNormal::Faces => m.face_normal(f),
				_ => mean[v].normalize_or(n[c]),
			};
			n[c] = n[c].lerp(want, a.factor).normalize_or(want);
			k += 1;
		}
	}
	m.set_attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(n.into()));
	Ok(json!({ "corners": k }))
}

fn group_name(m: &r3d_core::Mesh, name: &str) -> Result<String> {
	let n = if name.is_empty() { &m.active_group } else { name };
	if n.is_empty() {
		bail!("name a vertex group");
	}
	Ok(format!("{}{n}", attr::GROUP))
}

pub fn register(r: &mut Registry) {
	let n = "Mesh/Normals";
	r.add::<NoParams, _, _>("mesh.flip_normals", "Flip", "Turn the selected faces round.", |s, _| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			f.iter().for_each(|&f| t.flip_face(f));
			Ok(json!({ "flipped": f.len() }))
		})
	})
	.menu(n)
	.poll(in_edit_mode);
	r.add::<Recalc, _, _>("mesh.recalc_normals", "Recalculate Outside", "Let the selected faces look away from what they enclose.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			Ok(json!({ "flipped": recalc(t, &f, a.inside) }))
		})
	})
	.keys(&["edit:Shift+N"])
	.menu(n)
	.poll(in_edit_mode);
	r.add::<Normals, _, _>("mesh.set_normals", "Set Custom Normals", "Give the selected corners normals of their own, or take them away again.", |s, a| edit_flat(s, |m, c| set_normals(m, c, &a))).menu(n).drag(Drag::Factor("factor")).poll(in_edit_mode);
	for (id, label, name, doc) in [("mesh.mark_seam", "Mark Seam", attr::SEAM, "Mark the selected edges as UV seams, or clear the mark."), ("mesh.mark_sharp", "Mark Sharp", attr::SHARP_EDGE, "Mark the selected edges as sharp, or clear the mark.")] {
		r.add::<Mark, _, _>(id, label, doc, move |s, a| {
			edit(s, |t, _| {
				let e = t.sel_edges();
				some(&e, "edge")?;
				e.iter().for_each(|&e| t.set_bool(name, Domain::Edge, e, !a.clear));
				Ok(json!({ "marked": if a.clear { 0 } else { e.len() } }))
			})
		})
		.menu("Mesh/Edge")
		.poll(in_edit_mode);
	}
	for (id, label, name, domain, key, doc) in [
		("mesh.crease", "Edge Crease", attr::CREASE, Domain::Edge, "edit:Shift+E", "How sharp the selected edges stay under a subdivision surface."),
		("mesh.vert_crease", "Vertex Crease", attr::CREASE_VERT, Domain::Vertex, "", "How sharp the selected vertices stay under a subdivision surface."),
		("mesh.bevel_weight", "Edge Bevel Weight", attr::BEVEL_EDGE, Domain::Edge, "", "How strongly a bevel modifier limited by weight cuts the selected edges."),
		("mesh.vert_bevel_weight", "Vertex Bevel Weight", attr::BEVEL_VERT, Domain::Vertex, "", "How strongly a bevel modifier limited by weight cuts the selected vertices."),
	] {
		let c = r
			.add::<Value, _, _>(id, label, doc, move |s, a| {
				edit(s, |t, _| {
					let l = if domain == Domain::Edge { t.sel_edges() } else { t.sel_verts() };
					some(&l, if domain == Domain::Edge { "edge" } else { "vertex" })?;
					l.iter().for_each(|&i| t.set_float(name, domain, i, a.value.clamp(0.0, 1.0)));
					Ok(json!({ "set": l.len() }))
				})
			})
			.menu(if domain == Domain::Edge { "Mesh/Edge" } else { "Mesh/Vertex" })
			.drag(Drag::Factor("value"))
			.poll(in_edit_mode);
		if !key.is_empty() {
			c.keys(&[key]);
		}
	}
	for (id, label, flat) in [("mesh.shade_smooth", "Shade Smooth", false), ("mesh.shade_flat", "Shade Flat", true)] {
		r.add::<NoParams, _, _>(id, label, "Shading of the selected faces.", move |s, _| {
			edit(s, |t, _| {
				let f = t.sel_faces();
				some(&f, "face")?;
				f.iter().for_each(|&f| t.set_bool(attr::SHARP_FACE, Domain::Face, f, flat));
				t.drop_normals(f.to_vec());
				Ok(Json::Null)
			})
		})
		.menu("Mesh/Face")
		.poll(in_edit_mode);
	}
	r.add::<Slot, _, _>("mesh.assign_material", "Assign Material", "Give the selected faces a material slot.", |s, a| {
		let (o, id) = s.active_mesh()?;
		let slot = a.slot.unwrap_or(s.doc.objects.get(o).unwrap().active_material);
		let have = s.doc.meshes.get(id).unwrap().materials.len();
		if slot as usize >= have.max(1) {
			bail!("there is no material slot {slot}; the mesh has {have}");
		}
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			f.iter().for_each(|&f| t.set_int(attr::MATERIAL, Domain::Face, f, slot as i32));
			Ok(json!({ "slot": slot }))
		})
	})
	.menu("Mesh/Face")
	.poll(in_edit_mode);
	r.add::<Hide, _, _>("mesh.hide", "Hide Selected", "Hide the selected elements.", |s, a| {
		edit(s, |t, c| {
			let mode = select_mode(&c.tools);
			let on = |s: u8| (s != 0) != a.unselected;
			// what hangs on a hidden element is hidden with it
			match mode {
				Elem::Vert => t.verts().for_each(|v| if on(t.vsel[v as usize]) { t.vhide[v as usize] = 1 }),
				Elem::Edge => t.edges().for_each(|e| if on(t.esel[e as usize]) { t.ehide[e as usize] = 1 }),
				Elem::Face => t.faces().for_each(|f| if on(t.fsel[f as usize]) { t.fhide[f as usize] = 1 }),
			}
			for e in t.edges() {
				if t.ev[e as usize].iter().any(|&v| t.vhide[v as usize] != 0) {
					t.ehide[e as usize] = 1;
				}
			}
			for f in t.faces() {
				if t.face_edges(f).iter().any(|&e| t.ehide[e as usize] != 0) {
					t.fhide[f as usize] = 1;
				}
			}
			if mode != Elem::Vert {
				// and so is what only hidden elements used
				for e in t.edges() {
					if t.sides(e) > 0 && t.faces_of(e).all(|f| t.fhide[f as usize] != 0) {
						t.ehide[e as usize] = 1;
					}
				}
				for v in t.verts() {
					if t.valence(v) > 0 && t.edges_of(v).all(|e| t.ehide[e as usize] != 0) {
						t.vhide[v as usize] = 1;
					}
				}
			}
			select::flush(t, mode);
			Ok(Json::Null)
		})
	})
	.keys(&["edit:H"])
	.menu("Mesh/Show/Hide")
	.poll(in_edit_mode);
	r.add::<Reveal, _, _>("mesh.reveal", "Reveal Hidden", "Show everything again.", |s, a| {
		edit(s, |t, c| {
			let mode = select_mode(&c.tools);
			let mut n = 0;
			for (sel, hide) in [(&mut t.vsel, &mut t.vhide), (&mut t.esel, &mut t.ehide), (&mut t.fsel, &mut t.fhide)] {
				for (s, h) in sel.iter_mut().zip(hide.iter_mut()) {
					if *h != 0 {
						n += 1;
						*s = a.select as u8;
						*h = 0;
					}
				}
			}
			select::flush(t, mode);
			Ok(json!({ "revealed": n }))
		})
	})
	.keys(&["edit:Alt+H"])
	.menu("Mesh/Show/Hide")
	.poll(in_edit_mode);
	let g = "Mesh/Vertex Groups";
	r.add::<Group, _, _>("mesh.group_assign", "Assign to Vertex Group", "Give the selected vertices a weight in a vertex group; the group is made when missing.", |s, a| {
		edit(s, |t, _| {
			let name = group_name(t.mesh_header(), &a.name)?;
			let v = t.sel_verts();
			some(&v, "vertex")?;
			t.attr(&name, Domain::Vertex, AttrData::F32(Default::default()));
			for &v in &v {
				let old = t.float(&name, Domain::Vertex, v);
				let w = match a.mode.as_str() {
					"add" => old + a.weight,
					"subtract" => old - a.weight,
					_ => a.weight,
				};
				t.set_float(&name, Domain::Vertex, v, w.clamp(0.0, 1.0));
			}
			t.header_mut().active_group = name[attr::GROUP.len()..].into();
			Ok(json!({ "group": &name[attr::GROUP.len()..], "vertices": v.len() }))
		})
	})
	.menu(g)
	.poll(in_edit_mode);
	r.add::<Group, _, _>("mesh.group_remove", "Remove from Vertex Group", "Take the selected vertices out of a vertex group.", |s, a| {
		edit(s, |t, _| {
			let name = group_name(t.mesh_header(), &a.name)?;
			t.sel_verts().into_iter().for_each(|v| t.set_float(&name, Domain::Vertex, v, 0.0));
			Ok(Json::Null)
		})
	})
	.menu(g)
	.poll(in_edit_mode);
	r.add::<Measure, _, _>("mesh.measure", "Measure", "Area, volume, edge lengths, bounds and counts of the active mesh in world units. Volume is only given for closed parts.", |s, a| {
		let (o, id) = s.active_mesh()?;
		let w = s.doc.world_matrix(o);
		let m = s.doc.meshes.get(id).unwrap();
		Ok(measure(m, w, a.selected))
	})
	.menu("Mesh")
	.no_undo();
}

pub fn measure(m: &r3d_core::Mesh, w: glam::Mat4, selected: bool) -> Json {
	let p: Vec<Vec3> = m.positions.iter().map(|p| w.transform_point3(*p)).collect();
	let on = |n: &str, i: usize| !selected || m.bools(n).is_some_and(|b| b[i] != 0);
	let mut sides = vec![0i32; m.edges.len()];
	let mut turns = vec![0i32; m.edges.len()];
	let (mut area, mut volume) = (0.0f64, 0.0f64);
	m.triangulate(|f, t| {
		if on(attr::SEL_FACE, f) {
			let [a, b, c] = t.map(|c| p[m.corner_verts[c as usize] as usize].as_dvec3());
			area += (b - a).cross(c - a).length() * 0.5;
			volume += a.dot(b.cross(c)) / 6.0;
		}
	});
	for f in 0..m.faces() {
		if on(attr::SEL_FACE, f) {
			for c in m.face_range(f) {
				let e = m.corner_edges[c] as usize;
				sides[e] += 1;
				turns[e] += if m.edges[e][0] == m.corner_verts[c] { 1 } else { -1 };
			}
		}
	}
	let closed = m.faces() > 0 && sides.iter().zip(&turns).all(|(s, t)| (*s == 2 && *t == 0) || *s == 0) && area > 0.0;
	let (mut len, mut n, mut lo, mut hi) = (0.0f64, 0, f32::MAX, 0.0f32);
	for (i, e) in m.edges.iter().enumerate() {
		if on(attr::SEL_EDGE, i) {
			let l = p[e[0] as usize].distance(p[e[1] as usize]);
			(len, n, lo, hi) = (len + l as f64, n + 1, lo.min(l), hi.max(l));
		}
	}
	let q: Vec<Vec3> = p.iter().enumerate().filter(|x| on(attr::SEL_VERT, x.0)).map(|x| *x.1).collect();
	let (a, b) = q.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let mut j = json!({
		"vertices": q.len(), "edges": n, "faces": (0..m.faces()).filter(|&f| on(attr::SEL_FACE, f)).count(),
		"area": area, "closed": closed, "length": len,
	});
	if closed {
		j["volume"] = json!(volume);
	}
	if n > 0 {
		j["edge_length"] = json!({ "min": lo, "max": hi, "mean": len / n as f64 });
	}
	if !q.is_empty() {
		j["bounds"] = json!({ "min": a.to_array(), "max": b.to_array(), "size": (b - a).to_array() });
	}
	if q.len() == 2 {
		j["distance"] = json!(q[0].distance(q[1]));
	}
	j
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	#[test]
	fn outside_is_out() {
		for m in [zoo()[9].clone(), prim::torus(1.0, 0.3, 16, 8)] {
			let mut s = session(&m);
			run(&mut s, "mesh.face_mode", json!({}));
			run(&mut s, "mesh.select_random", json!({ "ratio": 0.4 }));
			run(&mut s, "mesh.flip_normals", json!({}));
			assert!(!closed(&mesh(&s)));
			run(&mut s, "mesh.select_all", json!({}));
			run(&mut s, "mesh.recalc_normals", json!({}));
			assert!(closed(&mesh(&s)) && (volume(&mesh(&s)) - volume(&m)).abs() < 1e-5);
			run(&mut s, "mesh.recalc_normals", json!({ "inside": true }));
			assert!((volume(&mesh(&s)) + volume(&m)).abs() < 1e-5);
		}
	}
	#[test]
	fn marks_and_numbers() {
		let mut s = session(&prim::cube(2.0));
		let r = run(&mut s, "mesh.measure", json!({}));
		assert!(r["area"] == 24.0 && r["volume"] == 8.0 && r["length"] == 24.0, "{r}");
		run(&mut s, "mesh.crease", json!({ "value": 0.5 }));
		run(&mut s, "mesh.mark_seam", json!({}));
		run(&mut s, "mesh.mark_sharp", json!({}));
		run(&mut s, "mesh.group_assign", json!({ "name": "Top", "weight": 0.5 }));
		run(&mut s, "mesh.group_assign", json!({ "mode": "add", "weight": 0.25 }));
		let m = mesh(&s);
		assert!(m.group("Top").unwrap().iter().all(|w| *w == 0.75) && m.floats(attr::CREASE).unwrap()[3] == 0.5);
		run(&mut s, "mesh.face_mode", json!({}));
		run(&mut s, "mesh.select", json!({ "faces": [0] }));
		run(&mut s, "mesh.hide", json!({}));
		run(&mut s, "mesh.select_all", json!({}));
		assert_eq!(mesh(&s).bools(attr::SEL_FACE).unwrap().iter().filter(|x| **x != 0).count(), 5);
		assert!(run(&mut s, "mesh.reveal", json!({}))["revealed"].as_u64().unwrap() >= 1);
		for k in ["faces", "direction", "point", "average", "smooth", "weighted"] {
			run(&mut s, "mesh.select_all", json!({}));
			run(&mut s, "mesh.set_normals", json!({ "kind": k }));
			assert!(mesh(&s).vec3s(attr::NORMAL).unwrap().iter().all(|n| (n.length() - 1.0).abs() < 1e-4), "{k}");
		}
		run(&mut s, "mesh.set_normals", json!({ "kind": "clear" }));
		assert!(mesh(&s).vec3s(attr::NORMAL).is_none());
		run(&mut s, "mesh.assign_material", json!({ "slot": 0 }));
		assert!(!try_run(&mut s, "mesh.assign_material", json!({ "slot": 5 })));
	}
}
