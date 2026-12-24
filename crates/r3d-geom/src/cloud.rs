//! A small body at every point of a cloud, as one mesh. A million of them move in every frame, so only the places of the
//! vertices are worked out anew: triangles and normals are the same for all clouds of that size, and what the points know
//! (speed, age, colour) stays with them and is looked up where it is asked for.
use crate::normals::oct;
use crate::tri::{MANY, NEXT, Normals, Shading, TriMesh};
use glam::Vec3;
use r3d_core::{Attribute, Buf, Domain, Mesh};
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// `n` copies of a list, each with its numbers shifted by `step`.
fn copies<T: Copy + Send + Sync>(l: &[T], n: usize, step: u32, shift: impl Fn(T, u32) -> T + Sync) -> Buf<T> {
	(0..n * l.len()).into_par_iter().with_min_len(MANY).map(|i| shift(l[i % l.len()], (i / l.len()) as u32 * step)).collect::<Vec<_>>().into()
}

impl TriMesh {
	/// `body` at every vertex of `points`, scaled by the attribute `radius`. `old` is the cloud of a moment ago.
	pub fn cloud(points: &Mesh, body: &Mesh, old: Option<&TriMesh>) -> TriMesh {
		let (n, v) = (points.verts(), body.verts());
		// while points are born their number changes in every frame: there is room for more, and the tables last
		let step = if n < 4096 { 1 } else { (n / 16).next_power_of_two() };
		let room = n.next_multiple_of(step);
		let radius = points.floats("radius").filter(|r| r.len() == n);
		// bodies nobody needs yet have no size
		let place = |i: usize| if i < n { (points.positions[i], radius.map_or(0.05, |r| r[i])) } else { (points.positions[0], 0.0) };
		let positions: Buf<Vec3> = (0..room * v).into_par_iter().with_min_len(MANY).map(|i| { let (p, r) = place(i / v); p + body.positions[i % v] * r }).collect::<Vec<_>>().into();
		let (low, high) = body.bounds().unwrap_or_default();
		let bounds = (0..n)
			.into_par_iter()
			.with_min_len(MANY)
			.map(|i| { let (p, r) = place(i); (p + low * r, p + high * r) })
			.reduce(|| (Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
		let key = NEXT.fetch_add(1, Ordering::Relaxed);
		let of = Some((Arc::new(Mesh { shape_keys: Vec::new(), ..points.clone() }), v as u32));
		let named = |m: &Mesh| Mesh { positions: positions.clone(), materials: points.materials.clone(), active_color: points.active_color.clone(), ..m.clone() };
		if let Some(t) = old.filter(|t| t.of.as_ref().is_some_and(|o| o.1 as usize == v) && t.positions.len() == room * v && t.indices.len() * 3 == room * body.corners()) {
			return TriMesh { key, bounds, src: named(&t.src), positions: positions.into(), of, ..t.clone() };
		}
		let (corners, faces) = body.tris();
		let normals: Vec<u32> = body.positions.iter().map(|p| oct(p.normalize_or(Vec3::Z))).collect();
		let verts: Vec<[u32; 3]> = corners.iter().map(|t| t.map(|c| body.corner_verts[c as usize])).collect();
		let three = |t: [u32; 3], k: u32| t.map(|c| c + k);
		let one = |c: u32, k: u32| c + k;
		let (v, c, f) = (v as u32, body.corners() as u32, body.faces() as u32);
		let mut src = Mesh { name: "Points".into(), corner_verts: copies(&body.corner_verts, room, v, one), face_offsets: (0..room as u32 * f + 1).into_par_iter().with_min_len(MANY).map(|i| i / f * c + body.face_offsets[(i % f) as usize]).collect::<Vec<_>>().into(), ..Default::default() };
		// a very big one, which is only looked at, does without edges
		if src.corners() < 3_000_000 {
			src.edges = copies(&body.edges, room, v, |e, k| e.map(|x| x + k));
			src.corner_edges = copies(&body.corner_edges, room, body.edges.len() as u32, one);
		} else {
			src.edges = vec![[0, 1]].into();
			src.corner_edges = vec![0; src.corners()].into();
		}
		TriMesh {
			key,
			kin: old.map_or(key, |t| t.kin),
			topology: key,
			indices: copies(&verts, room, v, three),
			normals: Some(Normals::Vertex(copies(&normals, room, 0, one))).into(),
			shade: Shading::Vertex,
			skin: None,
			uvs: None,
			slots: Default::default(),
			faces: copies(&faces, room, f, one),
			corners: copies(&corners, room, c, three),
			bounds,
			src: named(&src),
			joins: Default::default(),
			of,
			positions: positions.into(),
		}
	}
	/// An attribute, and how many vertices of the mesh share one value of it.
	pub fn attr(&self, name: &str) -> Option<(&Attribute, usize)> {
		match self.src.attrs.get(name) {
			Some(a) => Some((a, 1)),
			None => self.of.as_ref().and_then(|(p, per)| Some((p.attrs.get(name).filter(|a| a.domain == Domain::Vertex && !a.data.is_empty())?, *per as usize))),
		}
	}
	/// Does any vertex have a speed of its own?
	pub fn flies(&self, speed: &str) -> bool {
		self.speeds(speed).is_some_and(|(v, _)| v.iter().any(|v| *v != Vec3::ZERO))
	}
	fn speeds(&self, name: &str) -> Option<(&Buf<Vec3>, usize)> {
		let (a, per) = self.attr(name).filter(|a| a.0.domain == Domain::Vertex)?;
		let r3d_core::AttrData::Vec3(v) = &a.data else { return None };
		(v.len() * per <= self.positions.len()).then_some((v, per))
	}
	/// Every vertex moved on by its own speed for the time `t`; normals stay.
	pub fn flown(&self, speed: &str, t: f32) -> Option<TriMesh> {
		let (s, per) = self.speeds(speed)?;
		let positions: Vec<Vec3> = self.positions.par_iter().with_min_len(MANY).enumerate().map(|(i, p)| *p + s.get(i / per).map_or(Vec3::ZERO, |s| *s * t)).collect();
		Some(TriMesh { key: NEXT.fetch_add(1, Ordering::Relaxed), positions: Buf::from(positions).into(), skin: None, ..self.clone() })
	}
	/// The mesh itself with its vertices where they are; everything points know is on the vertices of their bodies, and
	/// there are no more bodies than points.
	pub fn whole(&self) -> Cow<'_, Mesh> {
		let Some((p, per)) = &self.of else {
			return if self.src.positions.same(&self.positions) { Cow::Borrowed(&self.src) } else { Cow::Owned(Mesh { positions: (*self.positions).clone(), ..self.src.clone() }) };
		};
		let (n, per, all) = (p.verts(), *per as usize, self.positions.len() / *per as usize);
		let cut = |l: usize| l / all * n;
		let mut m = Mesh { positions: self.positions[..n * per].to_vec().into(), ..self.src.clone() };
		m.corner_verts = m.corner_verts[..cut(m.corner_verts.len())].to_vec().into();
		m.face_offsets = m.face_offsets[..=cut(m.face_offsets.len() - 1)].to_vec().into();
		m.rebuild_edges(&[]);
		let from: Vec<u32> = (0..(n * per) as u32).map(|i| i / per as u32).collect();
		p.attrs.iter().filter(|(_, a)| a.domain == Domain::Vertex).for_each(|(k, a)| { m.set_attr(k, Domain::Vertex, a.data.gather(&from)); });
		Cow::Owned(m)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::prim;
	use r3d_core::AttrData;

	fn points(n: usize) -> Mesh {
		let mut p = Mesh { positions: (0..n).map(|i| Vec3::new(i as f32, 0.0, 0.0)).collect(), ..Default::default() };
		p.set_attr("radius", Domain::Vertex, AttrData::F32((0..n).map(|i| 0.1 + i as f32 * 1e-6).collect()));
		p.set_attr("velocity", Domain::Vertex, AttrData::Vec3((0..n).map(|i| Vec3::Y * i as f32).collect()));
		p
	}
	#[test]
	fn a_cloud_is_the_mesh_it_stands_for() {
		let body = prim::ico_sphere(1.0, 1);
		let p = points(3);
		let t = TriMesh::cloud(&p, &body, None);
		let m = t.whole().into_owned();
		m.check().unwrap();
		assert_eq!((m.verts(), m.faces(), m.floats("radius").unwrap()[body.verts()]), (3 * body.verts(), 3 * body.faces(), 0.1 + 1e-6));
		let u = TriMesh::new(&m);
		assert_eq!((&t.indices, &*t.positions, t.bounds), (&u.indices, &*u.positions, u.bounds));
		assert_eq!(t.attribute("velocity"), u.attribute("velocity"));
		assert!(t.flies("velocity"));
		let f = t.flown("velocity", 0.5).unwrap();
		assert!(f.positions[2 * body.verts()].abs_diff_eq(t.positions[2 * body.verts()] + Vec3::Y, 1e-6) && f.topology == t.topology);
		// normals look outwards: the first body stands at the origin
		let n = t.corner_normals().unwrap();
		assert!(t.indices[..body.faces()].iter().zip(n.iter()).all(|(v, n)| (0..3).all(|k| n[k] == oct(body.positions[v[k] as usize].normalize()))));
	}
	#[test]
	fn points_are_born_without_new_tables() {
		let body = Mesh::from_faces("Grain", vec![Vec3::ONE, Vec3::new(-1.0, -1.0, 1.0), Vec3::new(-1.0, 1.0, -1.0), Vec3::new(1.0, -1.0, -1.0)], &[[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]);
		let a = TriMesh::cloud(&points(100_000), &body, None);
		let b = TriMesh::cloud(&points(103_000), &body, Some(&a));
		assert!(a.topology == b.topology && a.key != b.key && a.indices.same(&b.indices));
		// what is not born yet cannot be seen
		assert!((103_000 * 4..b.positions.len()).all(|i| b.positions[i] == Vec3::ZERO) && b.attribute("radius").unwrap().len() == b.indices.len());
		assert_eq!(b.whole().verts(), 412_000);
		let c = TriMesh::cloud(&points(140_000), &body, Some(&b));
		assert!(c.topology != b.topology && c.kin == a.kin);
	}
}
