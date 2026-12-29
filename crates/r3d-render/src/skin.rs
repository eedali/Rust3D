//! Meshes that hang on bones are moved by the graphics card: per frame only the matrices of the bones go there.
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use r3d_geom::TriMesh;
use r3d_geom::tri::Shading;
use r3d_gpu::Gpu;
use r3d_gpu::wgpu::{BindGroupLayout, BindingType, Buffer, BufferBindingType, BufferUsages, ComputePipeline, ShaderStages};
use rayon::prelude::*;
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default, PartialEq)]
struct P {
	verts: u32,
	faces: u32,
	joins: u32,
	corners: u32,
	pos: u32,
	nrm: u32,
	idx: u32,
	soft: u32,
	pairs: u32,
	rest: u32,
	face: u32,
	vert: u32,
	start: u32,
	list: u32,
	owner: u32,
	joint: u32,
}
/// A mesh to be moved, and where its vertices and normals go (words of the scene's memory).
pub struct Task {
	pub mesh: Arc<TriMesh>,
	pub pos: u32,
	/// 0: no normals wanted
	pub nrm: u32,
	/// corners of the triangles as numbers of vertices; they are there already
	pub idx: u32,
	/// one normal per vertex; only for surfaces that are smooth everywhere
	pub soft: bool,
}
/// What stays the same from frame to frame.
struct Card {
	mesh: Arc<TriMesh>,
	data: Buffer,
	at: P,
	used: u64,
}
pub struct Skinner {
	layout: BindGroupLayout,
	steps: [ComputePipeline; 4],
	cards: Vec<Card>,
	/// normals on their way
	between: Buffer,
	tick: u64,
}
const ROW: u32 = 65535 * 64;

impl Skinner {
	pub fn new(gpu: &Gpu) -> Result<Skinner> {
		let b = |ty| BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None };
		let (ro, rw) = (b(BufferBindingType::Storage { read_only: true }), b(BufferBindingType::Storage { read_only: false }));
		let layout = gpu.layout("skin", ShaderStages::COMPUTE, &[b(BufferBindingType::Uniform), ro, ro, rw, rw]);
		let m = gpu.shader("skin", include_str!("skin.wgsl"))?;
		let step = |n: &str| gpu.compute("skin", &m, n, &[&layout]);
		Ok(Skinner { steps: [step("place")?, step("face")?, step("join")?, step("corner")?], layout, cards: Vec::new(), between: gpu.buffer("skin normals", 16, BufferUsages::STORAGE), tick: 0 })
	}
	/// Is there room for a mesh in one buffer? If not, its vertices are worked out on this side.
	pub fn takes(gpu: &Gpu, m: &TriMesh) -> bool {
		let Some(s) = &m.skin else { return false };
		let words = (m.verts() * 7 + s.rest.binding.slot.len() * 2 + m.src.corners() * 8 + m.src.faces() + 64) as u64;
		words * 4 <= gpu.device.limits().max_storage_buffer_binding_size.min(gpu.device.limits().max_buffer_size)
	}
	fn card(&mut self, gpu: &Gpu, t: &Task) -> usize {
		let m = &t.mesh;
		let s = m.skin.as_ref().expect("a mesh with bones");
		let same = |c: &Card| c.mesh.topology == m.topology && Arc::ptr_eq(&c.mesh.skin.as_ref().unwrap().rest, &s.rest) && (t.nrm == 0 || c.at.joins > 0);
		if let Some(k) = self.cards.iter().position(same) {
			self.cards[k].used = self.tick;
			return k;
		}
		let b = &s.rest.binding;
		let mut d: Vec<u32> = Vec::new();
		let mut at = P { verts: m.verts() as u32, corners: m.indices.len() as u32 * 3, ..Default::default() };
		d.extend(&b.start);
		at.pairs = d.len() as u32;
		d.par_extend(b.slot.par_iter().zip(&b.weight).with_min_len(4096).flat_map_iter(|(s, w)| [*s, w.to_bits()]));
		at.rest = d.len() as u32;
		d.extend_from_slice(bytemuck::cast_slice(&s.rest.positions));
		if let Some(j) = (t.nrm != 0).then(|| m.joins()).flatten() {
			(at.faces, at.joins) = (m.src.faces() as u32, j.vert.len() as u32);
			at.face = d.len() as u32;
			d.extend_from_slice(&m.src.face_offsets);
			at.vert = d.len() as u32;
			d.extend_from_slice(&m.src.corner_verts);
			at.start = d.len() as u32;
			d.extend_from_slice(&j.start);
			at.list = d.len() as u32;
			d.extend_from_slice(j.list.as_flattened());
			at.owner = d.len() as u32;
			d.extend_from_slice(&j.vert);
			if !j.whole {
				at.joint = d.len() as u32;
				d.par_extend(m.corners.par_iter().with_min_len(4096).flat_map_iter(|t| t.map(|c| j.of[c as usize])));
			}
		}
		self.cards.push(Card { mesh: m.clone(), data: gpu.storage("skin", &d), at, used: self.tick });
		self.cards.len() - 1
	}
	/// Move them all. What was written into `memory` before this is there by then.
	pub fn run(&mut self, gpu: &Gpu, memory: &Buffer, tasks: &[Task]) -> Result<()> {
		if tasks.is_empty() {
			return Ok(());
		}
		self.tick += 1;
		gpu.checked("skinning", || {
			let mut e = gpu.encoder("skin");
			let list: Vec<(P, usize)> = tasks
				.iter()
				.map(|t| {
					let k = self.card(gpu, t);
					(P { pos: t.pos, nrm: t.nrm, idx: t.idx, soft: t.soft as u32, ..self.cards[k].at }, k)
				})
				.collect();
			let words = list.iter().map(|(p, _)| p.faces as u64 * 3 + p.joins as u64).max().unwrap_or(0);
			if self.between.size() < words * 4 {
				self.between = gpu.buffer("skin normals", words * 4, BufferUsages::STORAGE);
			}
			let mut pass = e.begin_compute_pass(&Default::default());
			for ((p, k), t) in list.iter().zip(tasks) {
				let m: &[Mat4] = &t.mesh.skin.as_ref().unwrap().matrices;
				let (u, m) = (gpu.uniform("skin", p), gpu.storage("bones", m));
				let g = gpu.bind("skin", &self.layout, &[u.as_entire_binding(), self.cards[*k].data.as_entire_binding(), m.as_entire_binding(), memory.as_entire_binding(), self.between.as_entire_binding()]);
				pass.set_bind_group(0, &g, &[]);
				let flat = p.nrm == 0 || p.joins == 0;
				for (s, n) in self.steps.iter().zip([p.verts, p.faces, p.joins, p.corners]).take(if flat { 1 } else if t.soft { 3 } else { 4 }) {
					pass.set_pipeline(s);
					pass.dispatch_workgroups(n.div_ceil(64).min(65535), n.div_ceil(ROW), 1);
				}
			}
			drop(pass);
			gpu.submit(e);
			// an older state of a surface that is here now will hardly come back
			let now: Vec<u64> = list.iter().map(|l| self.cards[l.1].mesh.topology).collect();
			let tick = self.tick;
			self.cards.retain(|c| c.used == tick || (c.used + 60 > tick && !now.contains(&c.mesh.topology)));
		})
	}
}
/// Does the surface have normals, and is there one per vertex?
pub fn looks(m: &TriMesh) -> (bool, bool) {
	(m.shading() != Shading::Flat, m.shading() == Shading::Vertex)
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::{Quat, Vec2, Vec3};
	use r3d_core::{AttrData, Domain, attr};
	use r3d_geom::skin::{Binding, Rest, Skin};
	use r3d_geom::tri::Normals;

	fn open(n: u32) -> Vec3 {
		let p = Vec2::new((n & 0xffff) as u16 as i16 as f32, (n >> 16) as u16 as i16 as f32) / 32767.0;
		let z = 1.0 - p.x.abs() - p.y.abs();
		let t = (-z).max(0.0);
		Vec3::new(p.x - t * p.x.signum(), p.y - t * p.y.signum(), z).normalize()
	}
	/// The card gives what this side gives, up to rounding.
	#[test]
	fn as_on_this_side() {
		let gpu = Gpu::new().unwrap();
		let mut s = Skinner::new(&gpu).unwrap();
		// smooth everywhere, with sharp edges and flat faces, all flat; with a face of many corners
		for kind in 0..4 {
			let mut m = if kind == 3 { r3d_geom::prim::cone(1.0, 0.4, 2.0, 48, true) } else { r3d_geom::prim::torus(1.0, 0.35, 96, 48) };
			r3d_geom::prim::shade(&mut m, kind != 2);
			if kind == 1 || kind == 3 {
				let (e, f) = (m.edges.len(), m.faces());
				m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool((0..e).map(|i| (i % 5 == 0) as u8).collect()));
				m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool((0..f).map(|i| (i % 11 == 0) as u8).collect()));
			}
			let mut b = Binding { start: vec![0], ..Default::default() };
			for v in 0..m.verts() as u32 {
				let n = v % 5;
				b.slot.extend((0..n).map(|k| (v / 7 + k * 3) % 12));
				b.weight.extend((0..n).map(|k| (n - k) as f32 / (n * (n + 1) / 2) as f32));
				b.start.push(b.slot.len() as u32);
			}
			let rest = Arc::new(Rest::new(m.positions.clone(), Arc::new(b)));
			let still = TriMesh::new(&m);
			for time in 1..3 {
				let bone = |k: i32| {
					let a = (k * time) as f32;
					Mat4::from_scale_rotation_translation(Vec3::new(1.0 + 0.1 * a.sin(), 1.0, 1.0 - 0.05 * a.cos()), Quat::from_scaled_axis(Vec3::new(a.sin(), a.cos(), 0.3) * 0.4), Vec3::new(a.cos(), 0.2 * a.sin(), 0.1 * a) * 0.2)
				};
				let t = Arc::new(still.posed(Skin { rest: rest.clone(), matrices: Arc::new((0..12).map(bone).collect()) }));
				let (smooth, soft) = looks(&t);
				let (nv, nt) = (t.verts(), t.indices.len());
				let mut w = vec![7u32; 8 + nv * 3];
				let idx = w.len() as u32;
				w.extend_from_slice(t.indices.as_flattened());
				let nrm = w.len();
				w.extend(vec![0u32; nt * 3]);
				let mem = gpu.buffer_with("memory", &w, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
				let task = Task { mesh: t.clone(), pos: 8, nrm: if smooth { nrm as u32 } else { 0 }, idx, soft };
				s.run(&gpu, &mem, &[task]).unwrap();
				let got: Vec<u32> = gpu.read(&mem, 0, w.len() as u64 * 4).unwrap();
				assert_eq!(got[..8], w[..8]);
				assert_eq!(got[idx as usize..nrm], w[idx as usize..nrm]);
				let pos: &[Vec3] = bytemuck::cast_slice(&got[8..8 + nv * 3]);
				assert!(!t.positions.ready());
				let far = pos.iter().zip(t.positions.iter()).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
				let want: Vec<u32> = match &*t.normals {
					None => Vec::new(),
					Some(Normals::Vertex(n)) => n.to_vec(),
					Some(Normals::Corner(n)) => n.as_flattened().to_vec(),
				};
				let turned = want.iter().zip(&got[nrm..]).map(|(a, b)| open(*a).distance(open(*b))).fold(0.0, f32::max);
				println!("{kind} {time}: {far:e} {turned:e}, {} normals, soft {soft}", want.len());
				// an Apple M1 is 2.1e-4 off in one place, and below 7e-5 in 99 of 100
				assert!(far < 2e-6 && turned < 3e-4, "{kind} {time}: {far} {turned}");
				assert_eq!((smooth, soft), (kind != 2, kind == 0));
			}
		}
		// the two poses of a surface share what stays; surfaces that are gone are forgotten after a while
		assert_eq!(s.cards.len(), 4);
	}
}
