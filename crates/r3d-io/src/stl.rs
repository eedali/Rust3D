//! STL: triangles without anything else. Equal corners become one vertex again.
use crate::common::{Space, bits, same_points};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use r3d_core::Mesh;

pub fn read(b: &[u8], name: &str, sp: &Space) -> Result<Mesh> {
	let n = b.get(80..84).map(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize);
	let binary = n.is_some_and(|n| b.len() == 84 + n * 50) || !b.trim_ascii_start().starts_with(b"solid");
	let mut p: Vec<Vec3> = Vec::new();
	if binary {
		let n = n.context("not an STL file")?;
		ensure!(b.len() >= 84 + n * 50, "the file ends too early");
		p.reserve(n * 3);
		for t in b[84..84 + n * 50].as_chunks::<50>().0 {
			for c in 1..4 {
				let f = |i: usize| f32::from_le_bytes(t[c * 12 + i * 4..c * 12 + i * 4 + 4].try_into().unwrap());
				p.push(Vec3::new(f(0), f(1), f(2)));
			}
		}
	} else {
		let t = String::from_utf8_lossy(b);
		let mut w = t.split_ascii_whitespace();
		while let Some(x) = w.next() {
			if x == "vertex" {
				let mut f = || w.next().and_then(|v| v.parse::<f32>().ok()).context("a vertex without three numbers");
				p.push(Vec3::new(f()?, f()?, f()?));
			}
		}
		ensure!(p.len().is_multiple_of(3), "a facet does not have three corners");
	}
	ensure!(p.iter().all(|p| p.is_finite()), "the file holds numbers that are not finite");
	let (map, first) = same_points(p.len(), |i| bits(p[i]));
	let pos = first.iter().map(|i| sp.to_ours(p[*i as usize])).collect();
	let faces: Vec<[u32; 3]> = map.as_chunks::<3>().0.iter().map(|t| [t[0], t[1], t[2]]).filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect();
	Ok(Mesh::from_faces(name, pos, &faces))
}

pub fn write(l: &[crate::common::Body], sp: &Space) -> Vec<u8> {
	let mut out = vec![0u8; 84];
	out[..13].copy_from_slice(b"Rust3D binary");
	let mut n = 0u32;
	for b in l {
		let p: Vec<Vec3> = b.mesh.positions.iter().map(|p| sp.to_file(b.matrix.transform_point3(*p))).collect();
		let flip = crate::common::flipped(&b.matrix);
		b.mesh.triangulate(|_, t| {
			let mut q = t.map(|c| p[b.mesh.corner_verts[c as usize] as usize]);
			if flip {
				q.swap(1, 2);
			}
			let m = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero();
			for v in [m, q[0], q[1], q[2]] {
				v.to_array().iter().for_each(|f| out.extend_from_slice(&f.to_le_bytes()));
			}
			out.extend_from_slice(&[0, 0]);
			n += 1;
		});
	}
	out[80..84].copy_from_slice(&n.to_le_bytes());
	out
}
