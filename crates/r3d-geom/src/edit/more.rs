//! Modifiers used once, on the selected part of the mesh being edited.
use super::{edit_flat, in_edit_mode};
use crate::mods::{self, boolean, decimate, skin};
use crate::objects::Cut;
use crate::{flat, relax};
use anyhow::{Result, anyhow, bail};
use glam::Mat4;
use r3d_core::command::Drag;
use r3d_core::{AttrData, Domain, Mesh, NoParams, Registry, Session, attr};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

params! {
	struct Any {
		/// Kind of modifier; see defs.list with kind modifier
		kind: String,
		/// Settings by name
		params: BTreeMap<String, Json>,
		/// Work on the whole mesh, not only on what is selected
		all: bool,
		/// Join the changed part to the rest again where their borders still meet
		connect: bool = true,
	}
	struct Decimate {
		/// Share of the triangles that stay
		ratio: f32 = 0.5,
		/// Join pairs of triangles to quads again
		quads: bool,
	}
	struct Steps {
		/// How often
		iterations: u32 = 2,
	}
	struct Solidify {
		/// Thickness; negative goes the other way
		thickness: f32 = 0.01,
		/// Which side: -1 inwards, 1 outwards, 0 both
		offset: f32 = -1.0,
		/// Close the borders
		rim: bool = true,
	}
	struct Wire {
		/// Thickness of the bars
		thickness: f32 = 0.01,
		/// -1 inwards, 1 outwards, 0 both
		offset: f32,
		/// Same thickness everywhere
		even: bool = true,
		/// Bars along open borders too
		boundary: bool = true,
		/// Keep the faces between the bars
		keep_faces: bool,
	}
	struct SelfBoolean {
		/// difference (the selected part cuts the rest), union or intersect
		operation: Cut,
		/// The rest cuts the selected part
		swap: bool,
		/// Slower and safer: exact arithmetic
		exact: bool,
	}
	struct Intersect {
		/// Leave the pieces apart instead of joining them along the cut
		separate: bool,
	}
	struct Skin {
		/// Scale the radius by this
		factor: f32 = 1.0,
		/// Set the radius
		radius: Option<f32>,
	}
}

/// The mesh in two: what is not selected, and the selected faces.
fn halves(m: &Mesh, all: bool) -> Result<(Mesh, Mesh)> {
	let s = m.bools(attr::SEL_FACE);
	let on = |f: usize| all || s.is_some_and(|s| s[f] != 0);
	let (go, stay): (Vec<u32>, Vec<u32>) = (0..m.faces() as u32).partition(|&f| on(f as usize));
	if go.is_empty() {
		bail!("select at least one face");
	}
	let mut used = vec![false; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| used[e as usize] = true);
	let loose: Vec<u32> = (0..m.edges.len() as u32).filter(|&e| !used[e as usize]).collect();
	let mut near = vec![false; m.verts()];
	m.edges.iter().flatten().for_each(|&v| near[v as usize] = true);
	let alone: Vec<u32> = (0..m.verts() as u32).filter(|&v| !near[v as usize]).collect();
	let mut l = flat::parts(m, vec![(stay, loose, alone), (go, Vec::new(), Vec::new())]).into_iter();
	Ok((l.next().unwrap(), l.next().unwrap()))
}
/// Selected or not, everywhere.
fn mark(m: &mut Mesh, on: bool) {
	for (n, d) in [(attr::SEL_VERT, Domain::Vertex), (attr::SEL_EDGE, Domain::Edge), (attr::SEL_FACE, Domain::Face)] {
		m.set_attr(n, d, AttrData::Bool(vec![on as u8; m.domain_len(d)].into()));
	}
	m.attrs.retain(|n, _| !n.starts_with(".select_order"));
}
fn weld_border(a: &Mesh, b: &Mesh) -> Mesh {
	// only vertices of one side may meet vertices of the other
	let m = flat::join(&[(a, Mat4::IDENTITY), (b, Mat4::IDENTITY)]);
	let mut open = vec![0u32; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| open[e as usize] += 1);
	let mut rim = vec![false; m.verts()];
	m.edges.iter().zip(&open).filter(|x| *x.1 < 2).for_each(|(e, _)| e.iter().for_each(|&v| rim[v as usize] = true));
	let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element());
	let mut map = flat::near_map(&m.positions, size * 1e-6, Some(&rim));
	let cut = a.verts() as u32;
	for v in 0..map.len() {
		let t = map[v];
		if (t < cut) == ((v as u32) < cut) {
			map[v] = v as u32;
		}
	}
	// a vertex that is a target must stay itself
	for v in 0..map.len() {
		let t = map[v] as usize;
		map[v] = map[t];
	}
	flat::weld(&m, &map)
}
fn put(a: &mut Mesh, mut b: Mesh, connect: bool) -> Mesh {
	mark(a, false);
	mark(&mut b, true);
	if connect { weld_border(a, &b) } else { flat::join(&[(a, Mat4::IDENTITY), (&b, Mat4::IDENTITY)]) }
}

fn run_modifier(s: &mut Session, kind: &str, p: &BTreeMap<String, Json>, all: bool, connect: bool) -> Result<Json> {
	let (o, _) = s.active_mesh()?;
	let doc = s.doc.clone();
	let all = all || s.mode != r3d_core::Mode::Edit;
	edit_flat(s, |m, _| {
		let (mut rest, part) = if all { (Mesh::default(), m.clone()) } else { halves(m, false)? };
		let mut r = mods::once(&doc, o, kind, p, part)?;
		if all {
			if m.shape_keys.is_empty() || r.verts() != m.verts() {
				r.shape_keys.clear();
			}
			*m = r;
		} else {
			*m = put(&mut rest, r, connect);
		}
		Ok(json!({}))
	})
}
fn args<const N: usize>(l: [(&str, Json); N]) -> BTreeMap<String, Json> {
	l.into_iter().map(|(a, b)| (a.to_string(), b)).collect()
}

const PART: &str = ".part";
/// Cut faces along the lines where the selected part and the rest run through each other.
fn intersect(a: &Mesh, b: &Mesh, separate: bool) -> Result<Mesh> {
	let mut sides = [a.clone(), b.clone()];
	for (i, m) in sides.iter_mut().enumerate() {
		mark(m, i == 1);
		m.set_attr(PART, Domain::Face, AttrData::I32(vec![i as i32; m.faces()].into()));
	}
	let [a, b] = &sides;
	let cut = |x: &Mesh, y: &Mesh, op| boolean::boolean(x, std::slice::from_ref(y), op, &boolean::Options::default());
	let only = |m: &Mesh, i: i32| {
		let p = m.ints(PART).cloned().unwrap_or_default();
		let f: Vec<u32> = (0..m.faces() as u32).filter(|&f| p[f as usize] == i).collect();
		flat::part(m, &f, &[], &[])
	};
	let mut l = vec![only(&cut(a, b, boolean::Op::Difference)?, 0), only(&cut(b, a, boolean::Op::Difference)?, 1)];
	let both = cut(a, b, boolean::Op::Intersect)?;
	l.extend([only(&both, 0), only(&both, 1)]);
	let r = if separate {
		// every piece hangs together in itself
		let l: Vec<Mesh> = l.iter().map(|m| flat::weld_near(m, 1e-6)).collect();
		flat::join(&l.iter().map(|m| (m, Mat4::IDENTITY)).collect::<Vec<_>>())
	} else {
		let m = flat::join(&l.iter().map(|m| (m, Mat4::IDENTITY)).collect::<Vec<_>>());
		let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element());
		flat::weld_near(&m, size * 1e-6)
	};
	let mut r = r;
	r.attrs.remove(PART);
	// the new edges are what one works on next
	let c = r.attrs.remove(boolean::CUT);
	mark(&mut r, false);
	if let Some(AttrData::Bool(c)) = c.map(|c| c.data) {
		let mut v = vec![0u8; r.verts()];
		r.edges.iter().zip(c.iter()).filter(|x| *x.1 != 0).for_each(|(e, _)| e.iter().for_each(|&i| v[i as usize] = 1));
		r.set_attr(attr::SEL_EDGE, Domain::Edge, AttrData::Bool(c));
		r.set_attr(attr::SEL_VERT, Domain::Vertex, AttrData::Bool(v.into()));
	}
	Ok(r)
}

/// The same for parts of which at least one has a border.
fn intersect_open(m: &Mesh, separate: bool) -> Mesh {
	let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element());
	let mut t = crate::Topo::new(m);
	let on = t.sel_faces();
	let off: Vec<u32> = t.faces().filter(|&f| t.fsel[f as usize] == 0 && t.fhide[f as usize] == 0).collect();
	let seam = super::knife::run_through(&mut t, &on, &off, (size * 4e-6).max(1e-7));
	t.clear_selection();
	seam.iter().for_each(|&e| t.select_edge(e));
	if !separate {
		return flat::weld_near(&t.finish(), size * 4e-6);
	}
	let mut wall = vec![false; t.edges().max().map_or(0, |e| e as usize + 1)];
	seam.iter().for_each(|&e| wall[e as usize] = true);
	let mut seen = vec![false; t.faces().max().map_or(0, |f| f as usize + 1)];
	let ids: Vec<u32> = t.faces().collect();
	let mut part = vec![0i32; ids.len()];
	let place: rustc_hash::FxHashMap<u32, usize> = ids.iter().enumerate().map(|(i, f)| (*f, i)).collect();
	let mut n = 0;
	for &f in &ids {
		if !seen[f as usize] {
			t.flood(f, &mut seen, &|e| wall[e as usize]).into_iter().for_each(|f| part[place[&f]] = n);
			n += 1;
		}
	}
	let m = t.finish();
	let mut groups = vec![(Vec::new(), Vec::new(), Vec::new()); n as usize];
	part.iter().enumerate().for_each(|(f, p)| groups[*p as usize].0.push(f as u32));
	let mut used = vec![false; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| used[e as usize] = true);
	if let Some(g) = groups.first_mut() {
		g.1 = (0..m.edges.len() as u32).filter(|&e| !used[e as usize]).collect();
	}
	flat::join(&flat::parts(&m, groups).iter().map(|m| (m, Mat4::IDENTITY)).collect::<Vec<_>>())
}
fn no_border(m: &Mesh) -> bool {
	let mut n = vec![0u8; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| n[e as usize] = n[e as usize].saturating_add(1));
	n.iter().all(|n| *n == 2)
}

pub fn register(r: &mut Registry) {
	r.add::<Any, _, _>("mesh.modifier", "Run Modifier Once", "Run any modifier for good, in edit mode on the selected faces only.", |s, a| run_modifier(s, &a.kind, &a.params, a.all, a.connect)).menu("Mesh/Clean Up");
	r.add::<Decimate, _, _>("mesh.decimate", "Decimate", "Fewer triangles in the selected part; its border stays.", |s, a| {
		edit_flat(s, |m, _| {
			let (mut rest, part) = halves(m, false)?;
			let mut lock = vec![false; part.verts()];
			if rest.faces() > 0 {
				let mut n = vec![0u32; part.edges.len()];
				part.corner_edges.iter().for_each(|&e| n[e as usize] += 1);
				part.edges.iter().zip(&n).filter(|x| *x.1 == 1).for_each(|(e, _)| e.iter().for_each(|&v| lock[v as usize] = true));
			}
			let r = decimate::collapse(&part, a.ratio, Some(&lock), a.quads, 1.0);
			let n = (part.faces(), r.faces());
			*m = put(&mut rest, r, true);
			Ok(json!({ "selected_faces": [n.0, n.1] }))
		})
	})
	.poll(in_edit_mode)
	.drag(Drag::Factor("ratio"))
	.menu("Mesh/Clean Up");
	r.add::<Steps, _, _>("mesh.unsubdivide", "Un-Subdivide", "Take back subdivisions: every second vertex goes, quads become larger quads.", |s, a| {
		edit_flat(s, |m, _| {
			if m.bools(attr::SEL_FACE).is_some_and(|s| s.iter().all(|x| *x != 0)) {
				*m = decimate::unsubdivide(m, a.iterations.min(100));
				return Ok(json!({}));
			}
			let (mut rest, part) = halves(m, false)?;
			*m = put(&mut rest, decimate::unsubdivide(&part, a.iterations.min(100)), true);
			Ok(json!({}))
		})
	})
	.poll(in_edit_mode)
	.wheel("iterations")
	.menu("Mesh/Edge");
	r.add::<Solidify, _, _>("mesh.solidify", "Solidify", "Give the selected faces a thickness.", |s, a| run_modifier(s, "solidify", &args([("thickness", json!(a.thickness)), ("offset", json!(a.offset)), ("use_rim", json!(a.rim)), ("use_even_offset", json!(true))]), false, true))
		.poll(in_edit_mode)
		.drag(Drag::Length("thickness"))
		.menu("Mesh/Face");
	r.add::<Wire, _, _>("mesh.wireframe", "Wireframe", "Turn the edges of the selected faces into bars.", |s, a| run_modifier(s, "wireframe", &args([("thickness", json!(a.thickness)), ("offset", json!(a.offset)), ("use_even_offset", json!(a.even)), ("use_boundary", json!(a.boundary)), ("use_replace", json!(!a.keep_faces))]), false, false))
		.poll(in_edit_mode)
		.drag(Drag::Length("thickness"))
		.menu("Mesh/Face");
	r.add::<SelfBoolean, _, _>("mesh.intersect_boolean", "Intersect (Boolean)", "Boolean between the selected part and the rest of the mesh.", |s, a| {
		edit_flat(s, |m, _| {
			let (mut rest, mut part) = halves(m, false)?;
			if rest.faces() == 0 {
				bail!("select only one of the two parts (Ctrl+L selects what is connected)");
			}
			mark(&mut rest, false);
			mark(&mut part, true);
			let (x, y) = if a.swap { (part, rest) } else { (rest, part) };
			let mut r = boolean::boolean(&x, &[y], a.operation.op(), &boolean::Options { exact: a.exact, ..Default::default() })?;
			r.attrs.remove(boolean::CUT);
			*m = r;
			// selected are the faces that came from the selected part
			let mut t = crate::Topo::new(m);
			let f = t.sel_faces();
			t.clear_selection();
			f.into_iter().for_each(|f| t.select_face(f));
			*m = t.finish();
			Ok(json!({}))
		})
	})
	.poll(in_edit_mode)
	.menu("Mesh/Face");
	r.add::<Intersect, _, _>("mesh.intersect", "Intersect (Knife)", "Cut edges into the mesh where the selected part and the rest run through each other. A cut that ends inside a face, at the border of an open part, leaves that face whole.", |s, a| {
		edit_flat(s, |m, _| {
			let (rest, part) = halves(m, false)?;
			if rest.faces() == 0 {
				bail!("select only one of the two parts (Ctrl+L selects what is connected)");
			}
			*m = if no_border(&rest) && no_border(&part) { intersect(&rest, &part, a.separate)? } else { intersect_open(m, a.separate) };
			Ok(json!({}))
		})
	})
	.poll(in_edit_mode)
	.menu("Mesh/Face");
	r.add::<Skin, _, _>("mesh.skin_resize", "Skin Radius", "Set or scale the radius the skin modifier uses at the selected vertices.", |s, a| {
		edit_flat(s, |m, _| {
			let mut v = m.floats(skin::RADIUS).map_or_else(|| vec![0.25; m.verts()], |v| v.to_vec());
			let on = m.bools(attr::SEL_VERT).cloned().unwrap_or_default();
			let mut n = 0;
			for (v, _) in v.iter_mut().zip(on.iter()).filter(|x| *x.1 != 0) {
				*v = a.radius.unwrap_or(*v * a.factor).max(0.0);
				n += 1;
			}
			if n == 0 {
				return Err(anyhow!("nothing is selected"));
			}
			m.set_attr(skin::RADIUS, Domain::Vertex, AttrData::F32(v.into()));
			Ok(json!({ "changed": n }))
		})
	})
	.poll(in_edit_mode)
	.keys(&["edit:Ctrl+A"])
	.drag(Drag::Factor("factor"))
	.menu("Mesh/Vertex");
	r.add::<NoParams, _, _>("mesh.weights_smooth", "Smooth Weights", "Even out the weights of all vertex groups over the selected vertices.", |s, _| {
		edit_flat(s, |m, _| {
			let on = m.bools(attr::SEL_VERT).cloned().ok_or_else(|| anyhow!("nothing is selected"))?;
			let l = relax::Links::new(m.verts(), &m.edges);
			let names = m.group_names();
			for g in &names {
				let old = m.group(g).unwrap().clone();
				let new: Vec<f32> = (0..m.verts())
					.map(|v| {
						let n = l.of(v);
						if on[v] == 0 || n.is_empty() { old[v] } else { (old[v] + n.iter().map(|&i| old[i as usize]).sum::<f32>() / n.len() as f32) * 0.5 }
					})
					.collect();
				m.set_attr(&format!("{}{g}", attr::GROUP), Domain::Vertex, AttrData::F32(new.into()));
			}
			Ok(json!({ "groups": names.len() }))
		})
	})
	.poll(in_edit_mode)
	.menu("Mesh/Weights");
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	use glam::Vec3;
	fn two() -> Session {
		let c = prim::cube(2.0);
		let mut s = session(&flat::join(&[(&c, Mat4::IDENTITY), (&c, Mat4::from_translation(Vec3::ONE))]));
		run(&mut s, "mesh.select_none", json!({}));
		run(&mut s, "mesh.select", json!({ "faces": [6, 7, 8, 9, 10, 11] }));
		s
	}
	#[test]
	fn parts_cut_each_other() {
		for (op, v) in [("difference", 7.0), ("union", 15.0), ("intersect", 1.0)] {
			let mut s = two();
			run(&mut s, "mesh.intersect_boolean", json!({ "operation": op }));
			assert!((volume(&mesh(&s)) - v).abs() < 1e-5 && closed(&mesh(&s)), "{op}");
		}
		let mut s = two();
		let a = area(&mesh(&s));
		run(&mut s, "mesh.intersect", json!({}));
		let m = mesh(&s);
		// nothing is gone, and the seam is there: a ring of six edges
		assert!((area(&m) - a).abs() < 1e-4);
		assert_eq!(m.bools(attr::SEL_EDGE).unwrap().iter().filter(|x| **x != 0).count(), 6);
	}
	#[test]
	fn open_parts_cut_each_other() {
		// a sheet through a tube without lids: a ring of cuts in both
		let tube = |n: usize| {
			let t = |i: usize, z: f32| { let a = (i % n) as f32 / n as f32 * std::f32::consts::TAU; Vec3::new(a.cos(), a.sin(), z) };
			let mut m = Mesh::default();
			for i in 0..n {
				m = flat::join(&[(&m, Mat4::IDENTITY), (&Mesh::from_faces("t", vec![t(i, -1.0), t(i + 1, -1.0), t(i + 1, 1.0), t(i, 1.0)], &[[0u32, 1, 2, 3]]), Mat4::IDENTITY)]);
			}
			flat::weld_near(&m, 1e-5)
		};
		for (sheet, faces, ring) in [(prim::grid(4.0, 1, 1), 1, 12), (prim::grid(4.0, 7, 5), 35, 0)] {
			let tube = tube(12);
			let tilt = Mat4::from_rotation_x(0.2) * Mat4::from_rotation_y(0.13);
			for separate in [false, true] {
				let mut s = session(&flat::join(&[(&sheet, tilt), (&tube, Mat4::IDENTITY)]));
				let a = area(&mesh(&s));
				run(&mut s, "mesh.select_none", json!({}));
				run(&mut s, "mesh.select", json!({ "faces": (faces..faces + 12).collect::<Vec<_>>() }));
				run(&mut s, "mesh.intersect", json!({ "separate": separate }));
				let m = mesh(&s);
				m.check().unwrap();
				assert!((area(&m) - a).abs() < 1e-4, "{} {a}", area(&m));
				// every new edge lies on both: a unit from the axis or between two such places, and in the tilted plane
				let back = tilt.inverse();
				let cut: Vec<&[u32; 2]> = m.edges.iter().zip(m.bools(attr::SEL_EDGE).unwrap().iter()).filter(|x| *x.1 != 0).map(|x| x.0).collect();
				assert!(cut.iter().flat_map(|e| e.iter()).all(|&v| back.transform_point3(m.positions[v as usize]).z.abs() < 1e-5 && m.positions[v as usize].truncate().length() < 1.0 + 1e-5));
				let whole: f32 = cut.iter().map(|e| m.positions[e[0] as usize].distance(m.positions[e[1] as usize])).sum();
				let times = if separate { 4.0 } else { 1.0 };
				assert!(whole / times > 6.2 && whole / times < 6.4, "{whole}");
				if ring > 0 && !separate {
					assert_eq!(cut.len(), ring);
					// a disc and the sheet around it, and twelve sides in two
					assert_eq!(m.faces(), 24 + 3);
				}
				let mut t = crate::Topo::new(&m);
				let mut seen = vec![false; m.faces()];
				let parts = (0..m.faces() as u32).filter(|&f| !seen[f as usize] && !t.flood(f, &mut seen, &|_| false).is_empty()).count();
				assert_eq!(parts, if separate { 4 } else { 1 });
				t.clear_selection();
			}
		}
	}
	#[test]
	fn modifiers_on_a_part() {
		for m in zoo() {
			for (id, p) in [
				("mesh.decimate", json!({ "ratio": 0.4 })),
				("mesh.unsubdivide", json!({})),
				("mesh.solidify", json!({ "thickness": 0.1 })),
				("mesh.wireframe", json!({ "thickness": 0.05 })),
				("mesh.modifier", json!({ "kind": "subdivision", "params": { "levels": 1, "subdivision_type": "simple" } })),
				("mesh.modifier", json!({ "kind": "displace", "all": true })),
				("mesh.skin_resize", json!({ "factor": 2.0 })),
				("mesh.weights_smooth", json!({})),
			] {
				for ratio in [0.5, 1.0] {
					let mut s = session(&m);
					run(&mut s, "mesh.select_none", json!({}));
					run(&mut s, "mesh.select_mode", json!({ "mode": "face" }));
					run(&mut s, "mesh.select_random", json!({ "ratio": ratio }));
					try_run(&mut s, id, p.clone());
				}
			}
		}
		// the border still holds
		let mut s = session(&crate::subdiv::catmull_clark(&prim::cube(2.0), 3, &Default::default()));
		run(&mut s, "mesh.select_none", json!({}));
		run(&mut s, "mesh.select_mode", json!({ "mode": "face" }));
		run(&mut s, "mesh.select", json!({ "faces": (0..150).collect::<Vec<_>>() }));
		let v = volume(&mesh(&s));
		run(&mut s, "mesh.decimate", json!({ "ratio": 0.3 }));
		assert!(closed(&mesh(&s)) && (volume(&mesh(&s)) / v - 1.0).abs() < 0.05);
	}
}
