//! Fewer faces: by collapsing edges, by taking subdivisions back, or by joining what is flat.
use super::{at, def, factor, group, invert, remake, weights};
use crate::edit::{clean, knife};
use crate::flat;
use crate::lod::{Reduce, reduce};
use crate::modifier::{ModCtx, register as reg, transform_mesh};
use crate::topo::Topo;
use anyhow::Result;
use glam::{Mat4, Vec3};
use r3d_core::defs::PropDef;
use r3d_core::{Domain, Mesh};

/// Take one round of subdivision back: `labels` are 0 for old vertices, 1 for middles of edges, 2 for middles of faces.
fn labels(t: &Topo) -> Vec<u8> {
	let n = t.len(Domain::Vertex);
	let mut l = vec![255u8; n];
	let mut seen = vec![false; n];
	for start in t.verts() {
		if seen[start as usize] || t.corners_at(start).next().is_none() {
			continue;
		}
		// one connected piece
		let mut piece = vec![start];
		seen[start as usize] = true;
		let mut i = 0;
		while i < piece.len() {
			let v = piece[i];
			i += 1;
			for e in t.edges_of(v) {
				let w = t.other(e, v);
				if !std::mem::replace(&mut seen[w as usize], true) {
					piece.push(w);
				}
			}
		}
		if piece.iter().any(|&v| t.corners_at(v).any(|c| t.size(t.cf[c as usize]) != 4)) {
			continue;
		}
		let open = |v: u32| t.edges_of(v).any(|e| t.sides(e) == 1);
		// corners of a sheet and vertices with an odd number of edges tell where to begin
		let odd = |v: u32| if open(v) { t.valence(v) != 3 } else { t.valence(v) != 4 };
		let mut tries: Vec<(u32, u8)> = piece.iter().copied().filter(|&v| odd(v)).take(8).flat_map(|v| [(v, 0), (v, 2)]).collect();
		if tries.is_empty() {
			tries = piece.iter().copied().take(4).map(|v| (v, 0)).collect();
		}
		for (v, k) in tries {
			let mut now: rustc_hash::FxHashMap<u32, u8> = Default::default();
			now.insert(v, k);
			let mut todo = vec![v];
			let mut good = true;
			'grow: while let Some(v) = todo.pop() {
				for c in t.corners_at(v) {
					// v, next, opposite, previous
					let q = [t.next(c), t.next(t.next(c)), t.prev(c)].map(|c| t.cv[c as usize]);
					let want: [u8; 3] = match now[&v] {
						0 => [1, 2, 1],
						2 => [1, 0, 1],
						_ => match (now.get(&q[0]), now.get(&q[2])) {
							(Some(0), _) | (_, Some(2)) => [0, 1, 2],
							(Some(2), _) | (_, Some(0)) => [2, 1, 0],
							_ => continue,
						},
					};
					for (w, k) in q.into_iter().zip(want) {
						match now.get(&w) {
							Some(x) if *x != k => {
								good = false;
								break 'grow;
							}
							Some(_) => {}
							None => {
								now.insert(w, k);
								todo.push(w);
							}
						}
					}
				}
			}
			good &= now.len() == piece.len() && now.iter().all(|(&v, &k)| k != 1 || t.edges_of(v).filter(|&e| now[&t.other(e, v)] == 0).count() == 2) && now.iter().all(|(&v, &k)| k != 2 || !open(v));
			if good {
				now.into_iter().for_each(|(v, k)| l[v as usize] = k);
				break;
			}
		}
	}
	l
}

/// Undo subdivisions; two steps take one level back. A single step joins faces across alternating vertices. Pieces that
/// were never subdivided stay.
pub fn unsubdivide(m: &Mesh, steps: u32) -> Mesh {
	let mut m = m.clone();
	for _ in 0..steps / 2 {
		let mut t = Topo::new(&m);
		let l = labels(&t);
		let mids: Vec<u32> = t.verts().filter(|&v| l[v as usize] == 2).collect();
		if mids.is_empty() {
			break;
		}
		for v in mids {
			let g: Vec<u32> = t.corners_at(v).map(|c| t.cf[c as usize]).collect();
			clean::join_group(&mut t, g, &mut Vec::new());
			if t.v_ok(v) {
				t.kill_vert(v);
			}
		}
		for v in t.verts().collect::<Vec<_>>() {
			if l[v as usize] == 1 {
				t.dissolve_two(v);
			}
		}
		m = t.finish();
	}
	if steps % 2 == 1 {
		let mut t = Topo::new(&m);
		// colours like on a chess board, beginning where the surface is irregular
		let n = t.len(Domain::Vertex);
		let mut col = vec![255u8; n];
		let mut order: Vec<u32> = t.verts().collect();
		let odd = |v: u32| { let open = t.edges_of(v).any(|e| t.sides(e) == 1); t.valence(v) != if open { 3 } else { 4 } };
		order.sort_by_key(|&v| !odd(v));
		for s in order {
			if col[s as usize] != 255 {
				continue;
			}
			col[s as usize] = 0;
			let mut todo = std::collections::VecDeque::from([s]);
			while let Some(v) = todo.pop_front() {
				for e in t.edges_of(v).collect::<Vec<_>>() {
					let w = t.other(e, v) as usize;
					if col[w] == 255 {
						col[w] = 1 - col[v as usize];
						todo.push_back(w as u32);
					}
				}
			}
		}
		let gone: Vec<u32> = t.verts().filter(|&v| col[v as usize] == 1 && t.corners_at(v).all(|c| t.size(t.cf[c as usize]) == 4) && t.corners_at(v).next().is_some() && t.edges_of(v).all(|e| col[t.other(e, v) as usize] == 0)).collect();
		let mut hit: Vec<u32> = gone.iter().flat_map(|&v| t.corners_at(v).collect::<Vec<_>>()).collect();
		hit.sort_unstable();
		// a face loses its corner; what is left of all faces round the vertex is one polygon
		for &c in &hit {
			let (a, b) = (t.prev(c), t.next(c));
			if t.f_ok(t.cf[c as usize]) && t.size(t.cf[c as usize]) == 4 {
				t.split_face(a, b);
			}
		}
		for v in gone {
			let open = t.edges_of(v).any(|e| t.sides(e) == 1);
			let g: Vec<u32> = t.corners_at(v).map(|c| t.cf[c as usize]).collect();
			clean::join_group(&mut t, g, &mut Vec::new());
			if t.v_ok(v) {
				if open { t.dissolve_two(v); } else { t.kill_vert(v) }
			}
		}
		m = t.finish();
	}
	m
}

/// Collapse edges until `ratio` of the triangles is left.
pub fn collapse(m: &Mesh, ratio: f32, lock: Option<&[bool]>, quads: bool, uv_weight: f32) -> Mesh {
	let n = (m.triangles() as f32 * ratio.clamp(0.0, 1.0)).round() as usize;
	if ratio >= 1.0 {
		return m.clone();
	}
	let (r, _) = reduce(m, &Reduce { triangles: n.max(1), lock, uv_weight, ..Default::default() });
	if !quads {
		return r;
	}
	let mut t = Topo::new(&r);
	let f: Vec<u32> = t.faces().collect();
	clean::to_quads(&mut t, &f, 10f32.to_radians(), 40f32.to_radians(), &|_, _| false);
	t.finish()
}

fn decimate(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	match c.s("decimate_type").as_str() {
		"unsubdiv" => *m = unsubdivide(m, c.i("iterations").clamp(0, 100) as u32),
		"dissolve" => {
			let mut t = Topo::new(m);
			let by: Vec<String> = ["normal", "material", "seam", "sharp", "uv"].iter().filter(|n| c.b(&format!("delimit_{n}"))).map(|n| n.to_string()).collect();
			let copy = t.clone();
			let stay = clean::delimiter(&copy, &by)?;
			let (f, v): (Vec<u32>, Vec<u32>) = (t.faces().collect(), t.verts().collect());
			clean::limited(&mut t, &f, &v, c.f("angle_limit"), c.b("use_dissolve_boundaries"), &stay);
			*m = t.finish();
		}
		_ => {
			let ratio = c.f("ratio");
			let w = weights(c, m, "vertex_group", "invert_vertex_group");
			let k = c.f("vertex_group_factor");
			let quads = !c.b("use_collapse_triangulate") && m.triangles() > m.faces();
			if c.b("use_symmetry") {
				// one half, then the same again on the other side
				let a = super::axis_of(&c.s("symmetry_axis"));
				let eps = m.bounds().map_or(0.0, |(a, b)| (b - a).max_element()) * 1e-5;
				let mut t = Topo::new(m);
				let f: Vec<u32> = t.faces().collect();
				knife::cut_away(&mut t, &f, Vec3::ZERO, Vec3::AXES[a], eps, [false, true], false);
				let half = t.finish();
				let mid: Vec<bool> = half.positions.iter().map(|p| p[a].abs() <= eps).collect();
				let one = collapse(&half, ratio, Some(&mid), quads, 0.0);
				let mut two = one.clone();
				let mut s = Vec3::ONE;
				s[a] = -1.0;
				transform_mesh(&mut two, Mat4::from_scale(s));
				let n = one.verts() as u32;
				let map: Vec<u32> = (0..2 * n).map(|i| if i >= n && one.positions[(i - n) as usize][a].abs() <= eps { i - n } else { i }).collect();
				*m = flat::weld(&flat::join(&[(&one, Mat4::IDENTITY), (&two, Mat4::IDENTITY)]), &map);
				return Ok(());
			}
			let lock: Option<Vec<bool>> = w.map(|w| (0..m.verts()).map(|v| 1.0 - (1.0 - at(&Some(w.clone()), v)) * k.min(1.0) <= 1e-3).collect());
			*m = collapse(m, ratio, lock.as_deref(), quads, 0.0);
		}
	}
	Ok(())
}

pub(super) fn register() {
	reg(
		def("decimate", "Decimate", "generate", "Fewer faces, with as little change as possible", [
			PropDef::choice("decimate_type", &["collapse", "unsubdiv", "dissolve"]).desc("Collapse edges, take subdivisions back, or join flat faces"),
			factor("ratio", 1.0).desc("Share of the triangles to keep").show_if("decimate_type=collapse"),
			group().show_if("decimate_type=collapse"),
			invert().show_if("decimate_type=collapse"),
			factor("vertex_group_factor", 1.0).show_if("decimate_type=collapse"),
			PropDef::new("use_collapse_triangulate", false).desc("Do not join triangles to quads afterwards").show_if("decimate_type=collapse"),
			PropDef::new("use_symmetry", false).show_if("decimate_type=collapse"),
			PropDef::choice("symmetry_axis", &["x", "y", "z"]).show_if("decimate_type=collapse"),
			PropDef::new("iterations", 0).range(0.0, 100.0).desc("Two take one level of subdivision back").show_if("decimate_type=unsubdiv"),
			super::angle("angle_limit", 5.0).range(0.0, std::f64::consts::PI).show_if("decimate_type=dissolve"),
			PropDef::new("use_dissolve_boundaries", false).show_if("decimate_type=dissolve"),
			PropDef::new("delimit_normal", true).show_if("decimate_type=dissolve"),
			PropDef::new("delimit_material", false).show_if("decimate_type=dissolve"),
			PropDef::new("delimit_seam", false).show_if("decimate_type=dissolve"),
			PropDef::new("delimit_sharp", false).show_if("decimate_type=dissolve"),
			PropDef::new("delimit_uv", false).show_if("decimate_type=dissolve"),
		]),
		|c, g| remake(g, |m| decimate(c, m)),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::with;
	use super::*;
	use crate::{prim, subdiv, testing::*};
	use serde_json::json;
	#[test]
	fn subdivisions_can_be_undone() {
		for m in zoo() {
			if m.name.contains("Three") || m.faces() == 0 {
				continue;
			}
			for levels in [1, 2] {
				let s = subdiv::catmull_clark(&m, levels, &subdiv::Options { smooth: false, ..Default::default() });
				let u = unsubdivide(&s, 2 * levels);
				u.check().unwrap();
				if !(m.name == "Plane" || m.name == "Torus") {
					assert_eq!((u.verts(), u.edges.len(), u.faces()), (m.verts(), m.edges.len(), m.faces()), "{} {levels}", m.name);
				} else {
					assert_eq!(u.faces(), m.faces(), "{} {levels}", m.name);
				}
				assert!((area(&u) - area(&m)).abs() < area(&m) * 0.05 + 1e-6);
			}
		}
		let g = prim::grid(2.0, 8, 8);
		let u = unsubdivide(&g, 1);
		u.check().unwrap();
		assert!((area(&u) - 4.0).abs() < 1e-5 && u.faces() < 64 && u.faces() > 30, "{}", u.faces());
	}
	#[test]
	fn collapsed_and_flat() {
		let mut m = prim::uv_sphere(1.0, 64, 32);
		m.set_attr("group:G", Domain::Vertex, r3d_core::AttrData::F32(m.positions.iter().map(|p| (p.z > 0.0) as u32 as f32).collect()));
		let r = with(&m, "decimate", json!({ "ratio": 0.25 }));
		assert!(r.triangles() <= m.triangles() / 4 + 2 && (volume(&r) - volume(&m)).abs() < 0.03 && closed(&r), "{} {}", r.triangles(), volume(&r));
		// only the upper half
		let r = with(&m, "decimate", json!({ "ratio": 0.6, "vertex_group": "G" }));
		assert_eq!(r.positions.iter().filter(|p| p.z < -0.01).count(), m.positions.iter().filter(|p| p.z < -0.01).count());
		let mut c = subdiv::catmull_clark(&prim::cube(2.0), 3, &subdiv::Options { smooth: false, ..Default::default() });
		c.name = "C".into();
		let r = with(&c, "decimate", json!({ "decimate_type": "dissolve" }));
		assert_eq!((r.faces(), r.verts()), (6, 8));
		let r = with(&m, "decimate", json!({ "ratio": 0.3, "use_symmetry": true }));
		assert!(closed(&r) && r.positions.iter().all(|p| r.positions.iter().any(|q| (q.x + p.x).abs() < 1e-6 && q.y == p.y && q.z == p.z)));
	}
}
