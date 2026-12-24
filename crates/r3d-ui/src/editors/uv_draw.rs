//! Draws maps of texture coordinates on the graphics card: hundreds of thousands of faces at once. Corners, their marks
//! and the lists of triangles, lines and points stay on the card; moving the picture only sends a few numbers.
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use r3d_gpu::wgpu::*;
use r3d_gpu::{Gpu, storage_ro, uniform_at};
use std::sync::Arc;

/// Smooth edges: samples per pixel.
const SAMPLES: u32 = 4;
const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq, Debug, Default)]
pub struct Look {
	/// pixels per unit, up is up
	pub scale: [f32; 2],
	/// pixel of the origin
	pub shift: [f32; 2],
	pub size: [f32; 2],
	pub line: f32,
	pub dot: f32,
	pub dim: f32,
	pub mode: u32,
	pub halo: f32,
	pub pad: f32,
}
/// A mesh on the card.
pub struct Sheet {
	uv: Buffer,
	flags: Buffer,
	heat: Buffer,
	lists: [Buffer; 3],
	counts: [u32; 3],
}
fn fill<T: Pod>(g: &Gpu, b: &mut Buffer, data: &[T]) {
	let d: &[u8] = bytemuck::cast_slice(data);
	if b.size() < d.len() as u64 {
		*b = g.buffer("uv data", d.len() as u64 * 5 / 4, BufferUsages::STORAGE | BufferUsages::COPY_DST);
	}
	if !d.is_empty() {
		g.queue.write_buffer(b, 0, d);
	}
}
impl Sheet {
	pub fn new(g: &Gpu) -> Sheet {
		let b = || g.buffer("uv data", 16, BufferUsages::STORAGE | BufferUsages::COPY_DST);
		Sheet { uv: b(), flags: b(), heat: b(), lists: [b(), b(), b()], counts: [0; 3] }
	}
	pub fn uv(&mut self, g: &Gpu, uv: &[Vec2]) {
		fill(g, &mut self.uv, uv);
	}
	pub fn flags(&mut self, g: &Gpu, f: &[u32]) {
		fill(g, &mut self.flags, f);
	}
	pub fn heat(&mut self, g: &Gpu, h: &[f32]) {
		fill(g, &mut self.heat, h);
	}
	/// 0: corners of triangles, 1: pairs of corners (highest bit of the first: the border of an island), 2: points
	pub fn list(&mut self, g: &Gpu, k: usize, l: &[u32]) {
		fill(g, &mut self.lists[k], l);
		self.counts[k] = l.len() as u32;
	}
}
struct Target {
	size: (u32, u32),
	many: TextureView,
	shown: TextureView,
}
pub struct Painter {
	g: Arc<Gpu>,
	layout: BindGroupLayout,
	pipes: [RenderPipeline; 3],
	look: Buffer,
	target: Option<Target>,
	/// counts the textures: another number, another texture
	pub epoch: u64,
}
impl Painter {
	pub fn new(g: Arc<Gpu>) -> Result<Painter> {
		let layout = g.layout("uv", ShaderStages::VERTEX_FRAGMENT, &[uniform_at(false), storage_ro(), storage_ro(), storage_ro(), storage_ro()]);
		let m = g.shader("uv", include_str!("uv.wgsl"))?;
		let pipe = |vs: &str, fs: &str| {
			g.checked("uv", || {
				let l = g.device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some("uv"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
				g.device.create_render_pipeline(&RenderPipelineDescriptor {
					label: Some(vs),
					layout: Some(&l),
					vertex: VertexState { module: &m, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
					fragment: Some(FragmentState { module: &m, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(ColorTargetState { format: FORMAT, blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: ColorWrites::ALL })] }),
					primitive: PrimitiveState::default(),
					depth_stencil: None,
					multisample: MultisampleState { count: SAMPLES, ..Default::default() },
					multiview_mask: None,
					cache: None,
				})
			})
		};
		let pipes = [pipe("vs_face", "fs_face")?, pipe("vs_line", "fs_line")?, pipe("vs_dot", "fs_dot")?];
		let look = g.uniform("uv look", &Look::zeroed());
		Ok(Painter { layout, pipes, look, target: None, epoch: 0, g })
	}
	/// The picture as it was drawn last.
	pub fn shown(&self) -> Option<&TextureView> {
		self.target.as_ref().map(|t| &t.shown)
	}
	/// `what`: faces, lines, points. The picture lies over whatever is behind it.
	pub fn draw(&mut self, size: (u32, u32), look: Look, l: &[&Sheet], what: [bool; 3]) -> Result<()> {
		let g = &self.g;
		if self.target.as_ref().is_none_or(|t| t.size != size) {
			let make = |samples: u32, usage| {
				g.device
					.create_texture(&TextureDescriptor {
						label: Some("uv picture"),
						size: Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
						mip_level_count: 1,
						sample_count: samples,
						dimension: TextureDimension::D2,
						format: FORMAT,
						usage: TextureUsages::RENDER_ATTACHMENT | usage,
						view_formats: &[],
					})
					.create_view(&Default::default())
			};
			self.target = Some(g.checked("uv picture", || Target { size, many: make(SAMPLES, TextureUsages::empty()), shown: make(1, TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC) })?);
			self.epoch += 1;
		}
		let t = self.target.as_ref().unwrap();
		g.queue.write_buffer(&self.look, 0, bytemuck::bytes_of(&look));
		let mut e = g.encoder("uv");
		{
			let mut p = e.begin_render_pass(&RenderPassDescriptor {
				label: Some("uv"),
				color_attachments: &[Some(RenderPassColorAttachment { view: &t.many, depth_slice: None, resolve_target: Some(&t.shown), ops: Operations { load: LoadOp::Clear(Color::TRANSPARENT), store: StoreOp::Discard } })],
				..Default::default()
			});
			for k in (0..3).filter(|&k| what[k]) {
				p.set_pipeline(&self.pipes[k]);
				for s in l.iter().filter(|s| s.counts[k] > 0) {
					let b = g.bind("uv", &self.layout, &[self.look.as_entire_binding(), s.uv.as_entire_binding(), s.flags.as_entire_binding(), s.heat.as_entire_binding(), s.lists[k].as_entire_binding()]);
					p.set_bind_group(0, &b, &[]);
					match k {
						0 => p.draw(0..s.counts[0], 0..1),
						1 => p.draw(0..6, 0..s.counts[1] / 2),
						_ => p.draw(0..6, 0..s.counts[2]),
					}
				}
			}
		}
		g.submit(e);
		Ok(())
	}
}
