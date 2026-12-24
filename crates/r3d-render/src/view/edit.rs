//! Vertices, edges and faces of the mesh in edit mode on the graphics card.
use super::{Editing, fill};
use bytemuck::{Pod, Zeroable};
use r3d_core::{Mesh, attr};
use r3d_gpu::Gpu;
use r3d_gpu::wgpu::*;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Head {
	model: [[f32; 4]; 4],
	verts: u32,
	edges: u32,
	tris: u32,
	show: u32,
	first_edge: u32,
	first_vert: u32,
	id: u32,
	offset: f32,
}
pub struct EditBuffers {
	/// addresses of the arrays it was made from
	key: Vec<usize>,
	head: Buffer,
	bufs: [Buffer; 4],
	n: [u32; 4],
	/// mesh edge of every drawn one, when some are hidden
	drawn: Vec<u32>,
	pub show: u32,
}

const SEEN: [&str; 8] = [attr::SEL_VERT, attr::SEL_EDGE, attr::SEL_FACE, attr::HIDE_VERT, attr::HIDE_EDGE, attr::HIDE_FACE, attr::SEAM, attr::SHARP_EDGE];

fn key(m: &Mesh, show: u32) -> Vec<usize> {
	let mut k = vec![m.positions.key(), m.corner_verts.key(), m.edges.key(), show as usize];
	k.extend(SEEN.iter().chain([&attr::CREASE, &attr::BEVEL_EDGE]).map(|n| m.attrs.get(*n).map_or(0, |a| a.data.key())));
	k
}
impl EditBuffers {
	pub fn fits(&self, e: &Editing) -> bool {
		self.show == e.show && self.key == key(&e.mesh, e.show)
	}
	pub fn new(g: &Gpu, e: &Editing, old: Option<EditBuffers>) -> EditBuffers {
		let m = &e.mesh;
		let [sv, se, sf, hv, he, hf, seam, sharp] = SEEN.map(|n| m.bools(n));
		let on = |b: Option<&r3d_core::Buf<u8>>, i: usize| b.and_then(|b| b.get(i)).is_some_and(|x| *x != 0);
		let weight = |n: &str, i: usize| m.floats(n).and_then(|b| b.get(i)).is_some_and(|x| *x > 0.0);
		let verts: Vec<u32> = (0..m.verts()).map(|i| on(sv, i) as u32 | (on(hv, i) as u32) << 2).collect();
		// red seams, light blue sharp edges, purple creases, as in other programs
		let edges: Vec<[u32; 4]> = (0..m.edges.len())
			.filter(|&i| !on(he, i))
			.map(|i| {
				let own = if e.show & 16 == 0 && on(seam, i) {
					super::rgba(230, 60, 40, 255)
				} else if e.show & 32 == 0 && on(sharp, i) {
					super::rgba(60, 190, 240, 255)
				} else if e.show & 64 == 0 && weight(attr::CREASE, i) {
					super::rgba(200, 60, 200, 255)
				} else if e.show & 128 == 0 && weight(attr::BEVEL_EDGE, i) {
					super::rgba(60, 120, 240, 255)
				} else {
					0
				};
				[m.edges[i][0], m.edges[i][1], on(se, i) as u32, own]
			})
			.collect();
		let mut tris: Vec<[u32; 4]> = Vec::with_capacity(m.triangles());
		m.triangulate(|f, c| {
			if !on(hf, f) {
				let v = c.map(|c| m.corner_verts[c as usize]);
				tris.push([v[0], v[1], v[2], on(sf, f) as u32 | (f as u32) << 4]);
			}
		});
		let shown: Vec<u32> = if he.is_some_and(|h| h.iter().any(|x| *x != 0)) { (0..m.edges.len()).filter(|&i| !on(he, i)).map(|i| i as u32).collect() } else { Vec::new() };
		let mut b = match old {
			Some(o) => o,
			None => {
				let s = || g.buffer("edit", 16, BufferUsages::STORAGE | BufferUsages::COPY_DST);
				EditBuffers { key: Vec::new(), head: g.buffer("edit", size_of::<Head>() as u64, BufferUsages::UNIFORM | BufferUsages::COPY_DST), bufs: [s(), s(), s(), s()], n: [0; 4], drawn: Vec::new(), show: 0 }
			}
		};
		fill(g, &mut b.bufs[0], &m.positions);
		fill(g, &mut b.bufs[1], &verts);
		fill(g, &mut b.bufs[2], &edges);
		fill(g, &mut b.bufs[3], &tris);
		b.n = [m.verts() as u32, edges.len() as u32, tris.len() as u32, m.faces() as u32];
		b.show = e.show;
		b.key = key(m, e.show);
		b.drawn = shown;
		b
	}
	/// Where it stands; cheap enough to send every time.
	pub fn place(&self, g: &Gpu, e: &Editing) {
		let h = Head { model: e.matrix.to_cols_array_2d(), verts: self.n[0], edges: self.n[1], tris: self.n[2], show: self.show, first_edge: self.n[3], first_vert: self.n[3] + self.n[1], id: e.object.idx, offset: e.offset };
		g.queue.write_buffer(&self.head, 0, bytemuck::bytes_of(&h));
	}
	pub fn bind(&self, g: &Gpu, l: &BindGroupLayout) -> BindGroup {
		g.bind("edit", l, &[self.head.as_entire_binding(), self.bufs[0].as_entire_binding(), self.bufs[1].as_entire_binding(), self.bufs[2].as_entire_binding(), self.bufs[3].as_entire_binding()])
	}
	/// Vertices to draw for faces, edges and vertices.
	pub fn counts(&self) -> [u32; 3] {
		[self.n[2] * 3, self.n[1] * 6, self.n[0] * 6]
	}
	pub fn element(&self, id: u32) -> Option<(u32, u32)> {
		let i = id.checked_sub(1)?;
		let [v, e, _, f] = self.n;
		if i < f {
			Some((4, i))
		} else if i < f + e {
			// hidden edges are not drawn, so the numbers may have gaps
			Some((2, self.drawn.get((i - f) as usize).copied().unwrap_or(i - f)))
		} else {
			(i < f + e + v).then(|| (1, i - f - e))
		}
	}
}
