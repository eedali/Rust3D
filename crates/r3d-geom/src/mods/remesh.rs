//! A new, even mesh in the shape of the old one.
use super::{def, factor, len, remake, set_faces_smooth};
use crate::bvh::Tris;
use crate::flat;
use crate::lod::{Reduce, reduce};
use crate::modifier::{ModCtx, register as reg};
use crate::voxel::{Grid, Place, vert_tris};
use anyhow::{Result, bail};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Domain, Mesh, attr};
use rayon::prelude::*;

/// `smallest`: pieces with less than this share of the faces of the largest one are left out.
pub fn remesh(m: &Mesh, step: f32, how: Place, smallest: f32) -> Result<Mesh> {
	if m.faces() == 0 {
		bail!("the mesh has no faces");
	}
	let g = Grid::new(&m.positions, &vert_tris(m).0, step, 1)?;
	let (p, q) = g.surface(how);
	if q.is_empty() {
		bail!("the cells are too large, or the mesh does not enclose anything");
	}
	drop(g);
	let mut out = Mesh { name: m.name.clone(), materials: m.materials.clone(), positions: p.into(), face_offsets: (0..=q.len() as u32).map(|i| 4 * i).collect(), corner_verts: q.into_flattened().into(), ..Default::default() };
	let (e, ce) = flat::find_edges(out.verts(), &out.face_offsets, &out.corner_verts, &[]);
	(out.edges, out.corner_edges) = (e.into(), ce.into());
	if smallest > 0.0 {
		let (id, n) = flat::islands(&out);
		if n > 1 {
			let mut size = vec![0usize; n];
			(0..out.faces()).for_each(|f| size[id[out.corner_verts[4 * f] as usize] as usize] += 1);
			let most = *size.iter().max().unwrap() as f32 * smallest.min(1.0);
			if size.iter().any(|s| (*s as f32) < most) {
				out = flat::part(&out, &(0..out.faces() as u32).filter(|&f| size[id[out.corner_verts[4 * f as usize] as usize] as usize] as f32 >= most).collect::<Vec<_>>(), &[], &[]);
			}
		}
	}
	if let Some(mat) = m.ints(attr::MATERIAL).filter(|b| b.iter().any(|x| *x != b[0])) {
		let (t, _, f) = Tris::of(m);
		let l: Vec<i32> = (0..out.faces())
			.into_par_iter()
			.map(|k| {
				let c = out.face_verts(k).iter().map(|&v| out.positions[v as usize]).sum::<glam::Vec3>() * 0.25;
				t.nearest(c, f32::MAX).map_or(0, |h| mat[f[h.tri as usize] as usize])
			})
			.collect();
		out.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(l.into()));
	} else if let Some(mat) = m.ints(attr::MATERIAL).filter(|b| b.first().is_some_and(|x| *x != 0)) {
		let n = out.faces();
		out.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(vec![mat[0]; n].into()));
	}
	Ok(out)
}
/// Join small faces where the surface is flat; `k` is the error allowed, in cells.
pub fn adapt(m: &Mesh, step: f32, k: f32) -> Mesh {
	let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element()).max(1e-20);
	reduce(m, &Reduce { triangles: 1, error: step * k / size, ..Default::default() }).0
}

fn run(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let mode = c.s("mode");
	let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element());
	let step = if mode == "voxel" { c.f("voxel_size") } else { size / (c.f("scale").clamp(0.01, 0.99) * 2f32.powi(c.i("octree_depth").clamp(1, 10) as i32)) };
	let how = match mode.as_str() {
		"blocks" => Place::Middle,
		"sharp" => Place::Sharp(c.f("sharpness")),
		_ => Place::Mean,
	};
	let small = if mode != "voxel" && c.b("use_remove_disconnected") { c.f("threshold") } else { 0.0 };
	let smooth = c.b("use_smooth_shade");
	*m = remesh(m, step, how, small)?;
	let k = c.f("adaptivity");
	if mode == "voxel" && k > 0.0 {
		*m = adapt(m, step, k);
	}
	if !smooth {
		set_faces_smooth(m, |_| true, false);
	}
	Ok(())
}

pub(super) fn register() {
	reg(
		def("remesh", "Remesh", "generate", "A new mesh of even squares in the same shape; texture coordinates are lost", [
			PropDef::choice("mode", &["voxel", "blocks", "smooth", "sharp"]),
			len("voxel_size", 0.1).min(0.0).show_if("mode=voxel"),
			factor("adaptivity", 0.0).desc("Fewer faces where the surface is flat").show_if("mode=voxel"),
			PropDef::new("octree_depth", 4).range(1.0, 10.0).desc("Two to this power is the number of cells over the largest side").show_if("mode=blocks|smooth|sharp"),
			PropDef::new("scale", 0.9).range(0.01, 0.99).desc("Share of the grid the mesh takes").show_if("mode=blocks|smooth|sharp"),
			PropDef::new("sharpness", 1.0).min(0.0).desc("How firmly vertices are drawn to old edges").show_if("mode=sharp"),
			PropDef::new("use_remove_disconnected", true).show_if("mode=blocks|smooth|sharp"),
			factor("threshold", 0.05).desc("Pieces smaller than this share of the largest go").show_if("use_remove_disconnected=true"),
			PropDef::new("use_smooth_shade", false),
		]),
		|c, g| remake(g, |m| run(c, m)),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::with;
	use crate::{prim, testing::*};
	use serde_json::json;
	#[test]
	fn even_squares() {
		let m = decorate(prim::torus(1.0, 0.4, 32, 16), 2);
		let r = with(&m, "remesh", json!({ "voxel_size": 0.06 }));
		assert!(closed(&r) && euler(&r) == 0 && (volume(&r) - volume(&m)).abs() < 0.05);
		assert!(r.ints(r3d_core::attr::MATERIAL).unwrap().contains(&2));
		let a = with(&prim::cube(2.0), "remesh", json!({ "voxel_size": 0.1, "adaptivity": 1.0 }));
		assert!(a.faces() < 2000 && (volume(&a) - 8.0).abs() < 0.3, "{} {}", a.faces(), volume(&a));
		for mode in ["blocks", "smooth", "sharp"] {
			let r = with(&prim::cube(2.0), "remesh", json!({ "mode": mode }));
			assert!(closed(&r) && euler(&r) == 2 && (volume(&r) - 8.0).abs() < 1.3, "{mode} {}", volume(&r));
		}
	}
}
