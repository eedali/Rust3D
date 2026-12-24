//! Skin: limbs round a skeleton of edges. Every end of an edge gets a square frame; where edges branch, the frames round
//! the vertex are wrapped by their convex hull (in the manner of B-Mesh, Ji, Liu & Wang 2010).
use super::{def, factor, len, remake};
use crate::edit::clean;
use crate::hull;
use crate::modifier::{ModCtx, register as reg};
use crate::relax::{self, Links};
use crate::topo::Topo;
use anyhow::{Result, bail};
use glam::{Quat, Vec3};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Domain, Mesh, attr};

/// Vertex attribute with the radius of the skin.
pub const RADIUS: &str = "skin_radius";

fn skin(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	if m.edges.is_empty() {
		bail!("the mesh has no edges to put a skin on");
	}
	let r0 = c.f("radius");
	let own = m.floats(RADIUS).cloned();
	let rad = |v: usize| own.as_ref().map_or(r0, |o| if o[v] > 0.0 { o[v] } else { r0 }).max(1e-5);
	let l = Links::new(m.verts(), &m.edges);
	let p = &m.positions;
	// a direction across every edge that turns as little as possible along the limbs
	let n = m.verts();
	let mut across = vec![Vec3::ZERO; m.edges.len()];
	let mut seen = vec![false; n];
	let mut order: Vec<usize> = (0..n).collect();
	order.sort_by_key(|&v| if l.of(v).len() == 1 { 0 } else { 1 });
	let link = |v: usize| (l.at[v] as usize..l.at[v + 1] as usize).map(|i| (l.to[i] as usize, l.edge[i] as usize));
	for s in order {
		if seen[s] {
			continue;
		}
		seen[s] = true;
		let mut todo = vec![(s, None::<(Vec3, Vec3)>)];
		while let Some((v, from)) = todo.pop() {
			for (w, e) in link(v) {
				if across[e] != Vec3::ZERO {
					continue;
				}
				let d = (p[w] - p[v]).normalize_or(Vec3::Z);
				let x = match from {
					Some((d0, x0)) => Quat::from_rotation_arc(d0, d) * x0,
					None => { let k = if d.z.abs() < 0.9 { Vec3::Z } else { Vec3::Y }; d.cross(k) }
				};
				across[e] = (x - d * d.dot(x)).normalize_or(d.any_orthonormal_vector());
				if !seen[w] {
					seen[w] = true;
					todo.push((w, Some((d, across[e]))));
				}
			}
		}
	}
	let mut pos: Vec<Vec3> = Vec::new();
	let mut faces: Vec<Vec<u32>> = Vec::new();
	// a square looking along d: counter-clockwise seen from its tip
	let frame = |pos: &mut Vec<Vec3>, o: Vec3, d: Vec3, x: Vec3, r: f32| -> [u32; 4] {
		let x = (x - d * d.dot(x)).normalize_or(d.any_orthonormal_vector());
		let y = d.cross(x);
		let k = pos.len() as u32;
		pos.extend([(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].map(|(a, b)| o + (x * a + y * b) * r));
		[k, k + 1, k + 2, k + 3]
	};
	// frame at both ends of every edge, looking from its first to its second vertex
	let mut ends = vec![[[0u32; 4]; 2]; m.edges.len()];
	let mut soft = Vec::new();
	for v in 0..n {
		let near: Vec<(usize, usize)> = link(v).collect();
		let r = rad(v);
		let dir = |w: usize| (p[w] - p[v]).normalize_or(Vec3::Z);
		let side = |e: usize| (m.edges[e][0] as usize != v) as usize;
		let sign = |e: usize| if side(e) == 0 { 1.0 } else { -1.0 };
		match near.len() {
			0 => {
				let (a, b) = (frame(&mut pos, p[v] - Vec3::Z * r, Vec3::Z, Vec3::X, r), frame(&mut pos, p[v] + Vec3::Z * r, Vec3::Z, Vec3::X, r));
				faces.push(a.iter().rev().copied().collect());
				faces.push(b.to_vec());
				(0..4).for_each(|i| faces.push(vec![a[i], a[(i + 1) % 4], b[(i + 1) % 4], b[i]]));
			}
			1 => {
				let (w, e) = near[0];
				let f = frame(&mut pos, p[v], dir(w) * sign(e), across[e], r);
				ends[e][side(e)] = f;
				let mut cap = f.to_vec();
				if side(e) == 0 {
					cap.reverse();
				}
				faces.push(cap);
			}
			2 => {
				let ((w0, e0), (w1, e1)) = (near[0], near[1]);
				let d = (dir(w1) - dir(w0)).normalize_or(dir(w1));
				let f = frame(&mut pos, p[v], d, across[e0], r);
				// seen from behind the square runs the other way round
				let back = [f[1], f[0], f[3], f[2]];
				ends[e1][side(e1)] = if side(e1) == 0 { f } else { back };
				ends[e0][side(e0)] = if side(e0) == 0 { back } else { f };
			}
			_ => {
				let first = pos.len();
				let mut own = Vec::new();
				for &(w, e) in &near {
					let d = dir(w);
					// far enough out that no other frame reaches past this one, and no further than the middle of the edge
					let tan = near.iter().filter(|x| x.0 != w).map(|&(o, _)| { let a = d.dot(dir(o)).clamp(-1.0, 1.0).acos(); (a * 0.5).tan() }).fold(f32::MAX, f32::min).max(1e-3);
					let mut h = r * 1.4143 / tan;
					let most = p[v].distance(p[w]) * 0.45;
					let mut r = r;
					if h > most {
						h = most;
						r = r.min(h * tan / 1.4143);
					}
					h = h.max(r);
					let f = frame(&mut pos, p[v] + d * h.min(most.max(1e-6)), d * sign(e), across[e], r);
					ends[e][side(e)] = f;
					own.push(f);
				}
				soft.extend(first as u32..pos.len() as u32);
				if let Some(h) = hull::hull(&pos[first..]) {
					for t in h {
						// the squares themselves stay open for the limbs
						if t.iter().any(|i| i / 4 != t[0] / 4) {
							faces.push(t.iter().map(|i| first as u32 + i).collect());
						}
					}
				}
			}
		}
	}
	for (e, [a, b]) in ends.iter().enumerate() {
		if m.edges[e][0] == m.edges[e][1] {
			continue;
		}
		// the turn that twists least
		let k = (0..4).min_by(|&i, &j| { let s = |k: usize| (0..4).map(|q| pos[a[q] as usize].distance_squared(pos[b[(q + k) % 4] as usize])).sum::<f32>(); s(i).total_cmp(&s(j)) }).unwrap();
		for q in 0..4 {
			let f = [a[q], a[(q + 1) % 4], b[(q + 1 + k) % 4], b[(q + k) % 4]];
			faces.push(f.to_vec());
		}
	}
	let mut out = Mesh { materials: m.materials.clone(), ..Mesh::from_faces(&m.name, pos, &faces) };
	let k = c.f("branch_smoothing");
	if k > 0.0 && !soft.is_empty() {
		let mut w = vec![0.0; out.verts()];
		soft.iter().for_each(|&v| w[v as usize] = k);
		let mut p = out.positions.to_vec();
		relax::smooth(&mut p, &Links::new(out.verts(), &out.edges), &|v| w[v], Vec3::ONE, 2);
		out.positions = p.into();
	}
	let mut t = Topo::new(&out);
	let tris: Vec<u32> = t.faces().filter(|&f| t.size(f) == 3).collect();
	clean::to_quads(&mut t, &tris, 60f32.to_radians(), 70f32.to_radians(), &|_, _| false);
	let mut out = t.finish();
	if !c.b("use_smooth_shade") {
		let n = out.faces();
		out.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1; n].into()));
	}
	*m = out;
	Ok(())
}

pub(super) fn register() {
	reg(
		def("skin", "Skin", "generate", "Grow limbs round edges. The vertex attribute skin_radius, set with mesh.skin_resize, gives the size.", [len("radius", 0.25).min(0.0).desc("Where the mesh has no radius of its own"), factor("branch_smoothing", 0.0), PropDef::new("use_smooth_shade", false)]),
		|c, g| remake(g, |m| skin(c, m)),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::with;
	use super::*;
	use crate::testing::*;
	use serde_json::json;
	#[test]
	fn limbs_are_closed() {
		let p = vec![Vec3::ZERO, Vec3::Z * 2.0, Vec3::new(1.5, 0.0, 3.0), Vec3::new(-1.5, 0.2, 3.0), Vec3::new(0.0, 0.4, 4.0), Vec3::new(2.0, 1.0, 3.5), Vec3::X * 9.0];
		let mut m = Mesh::from_faces("Tree", p, &[] as &[[u32; 3]]);
		m.rebuild_edges(&[[0, 1], [1, 2], [3, 1], [1, 4], [2, 5]]);
		for k in [0.0, 0.7] {
			let s = with(&m, "skin", json!({ "radius": 0.2, "branch_smoothing": k }));
			// the limbs and a cube round the lone vertex
			assert!(closed(&s) && euler(&s) == 4 && volume(&s) > 0.5, "{} {}", euler(&s), volume(&s));
		}
		// a ring
		let mut r = crate::prim::circle(2.0, 8, false);
		r.name = "Ring".into();
		let s = with(&r, "skin", json!({ "radius": 0.2 }));
		assert!(closed(&s) && euler(&s) == 0 && volume(&s) > 1.0);
	}
}
