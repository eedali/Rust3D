//! What the compositor keeps on the graphics card: textures that are used again, and kernels by their text.
use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use r3d_gpu::{Gpu, storage_ro, storage_rw};
use rustc_hash::FxHashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use wgpu::*;

/// What a picture holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fmt {
	/// colour with cover; half floats while working, whole ones in finished frames
	Color,
	/// one number
	Num,
	/// four numbers that need all their digits
	Full,
}
impl Fmt {
	pub fn on(self, precise: bool) -> TextureFormat {
		match self {
			Fmt::Color if !precise => TextureFormat::Rgba16Float,
			Fmt::Num => TextureFormat::R32Float,
			_ => TextureFormat::Rgba32Float,
		}
	}
}
pub(crate) fn wgsl_format(f: TextureFormat) -> &'static str {
	match f {
		TextureFormat::Rgba16Float => "rgba16float",
		TextureFormat::R32Float => "r32float",
		TextureFormat::Rgba8Unorm => "rgba8unorm",
		_ => "rgba32float",
	}
}

struct Shelf {
	free: Mutex<Vec<(Texture, TextureView, u64)>>,
	now: AtomicU64,
}
/// A picture on the card. Goes back to the shelf when nobody looks at it any more.
pub struct Tex {
	pub tex: Texture,
	pub view: TextureView,
	pub w: u32,
	pub h: u32,
	shelf: Weak<Shelf>,
}
impl Tex {
	pub fn format(&self) -> TextureFormat {
		self.tex.format()
	}
	pub fn bytes(&self) -> u64 {
		self.w as u64 * self.h as u64 * self.tex.format().block_copy_size(None).unwrap_or(16) as u64
	}
}
/// A picture that is not used again.
pub(crate) fn lone(tex: Texture) -> Tex {
	let view = tex.create_view(&TextureViewDescriptor::default());
	Tex { w: tex.width(), h: tex.height(), view, tex, shelf: Weak::new() }
}
impl Drop for Tex {
	fn drop(&mut self) {
		if let Some(s) = self.shelf.upgrade() {
			let now = s.now.load(Ordering::Relaxed);
			s.free.lock().push((self.tex.clone(), self.view.clone(), now));
		}
	}
}
impl std::fmt::Debug for Tex {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}x{} {:?}", self.w, self.h, self.tex.format())
	}
}

pub(crate) struct Pipe {
	pub pipe: ComputePipeline,
	pub layout: BindGroupLayout,
}
/// What a kernel is given beside its numbers.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Shape {
	pub tex: usize,
	pub buf: usize,
	pub out: [Option<TextureFormat>; 2],
}

pub(crate) struct Card {
	pub gpu: Arc<Gpu>,
	shelf: Arc<Shelf>,
	pipes: Mutex<FxHashMap<u64, Arc<Pipe>>>,
	laid: Mutex<Option<Buffer>>,
	pub smp: Sampler,
	/// numbers of all kernels of one submission
	pub arena: Buffer,
}
pub(crate) const ARENA: u64 = 8 << 20;

impl Card {
	pub fn new(gpu: Arc<Gpu>) -> Card {
		let smp = gpu.device.create_sampler(&SamplerDescriptor { label: Some("comp"), mag_filter: FilterMode::Linear, min_filter: FilterMode::Linear, ..Default::default() });
		let arena = gpu.buffer("comp numbers", ARENA, BufferUsages::STORAGE | BufferUsages::COPY_DST);
		Card { gpu, shelf: Arc::new(Shelf { free: Mutex::default(), now: AtomicU64::new(0) }), pipes: Mutex::default(), laid: Mutex::default(), smp, arena }
	}
	/// Textures nobody took for a few rounds are let go.
	pub fn tick(&self) {
		let now = self.shelf.now.fetch_add(1, Ordering::Relaxed) + 1;
		self.shelf.free.lock().retain(|t| now - t.2 < 8);
	}
	pub fn tex(&self, w: u32, h: u32, f: TextureFormat) -> Result<Arc<Tex>> {
		let (w, h) = (w.max(1), h.max(1));
		let mut free = self.shelf.free.lock();
		let (tex, view) = match free.iter().position(|t| t.0.width() == w && t.0.height() == h && t.0.format() == f) {
			Some(i) => {
				let t = free.swap_remove(i);
				(t.0, t.1)
			}
			None => {
				drop(free);
				let make = || {
					let usage = TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC;
					let t = self.gpu.texture("comp", w, h, f, usage, None);
					let v = t.create_view(&TextureViewDescriptor::default());
					(t, v)
				};
				match self.gpu.checked("compositor picture", make) {
					Ok(t) => t,
					Err(_) => {
						// give back what lies about and try once more
						self.shelf.free.lock().clear();
						let _ = self.gpu.wait(None);
						self.gpu.checked("compositor picture", make)?
					}
				}
			}
		};
		Ok(Arc::new(Tex { tex, view, w, h, shelf: Arc::downgrade(&self.shelf) }))
	}
	/// A picture as four floats per pixel in a buffer, which the next call uses again.
	pub fn lay(&self, t: &Tex) -> Result<Buffer> {
		const SRC: &str = "@group(0) @binding(0) var t: texture_2d<f32>;\n@group(0) @binding(1) var<storage, read_write> o: array<vec4f>;\n@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) { let z = textureDimensions(t); if (any(id.xy >= z)) { return; } o[id.y * z.x + id.x] = textureLoad(t, id.xy, 0); }";
		let g = &self.gpu;
		let made = self.pipes.lock().get(&1).cloned();
		let p = match made {
			Some(p) => p,
			None => {
				let layout = g.layout("comp lay", ShaderStages::COMPUTE, &[BindingType::Texture { sample_type: TextureSampleType::Float { filterable: true }, view_dimension: TextureViewDimension::D2, multisampled: false }, storage_rw()]);
				let pipe = g.compute("comp lay", &g.shader("comp lay", SRC)?, "main", &[&layout])?;
				let p = Arc::new(Pipe { pipe, layout });
				self.pipes.lock().insert(1, p.clone());
				p
			}
		};
		let bytes = t.w as u64 * t.h as u64 * 16;
		let mut l = self.laid.lock();
		let b = match l.take().filter(|b| b.size() == bytes) {
			Some(b) => b,
			None => g.checked("compositor output", || g.buffer("comp output", bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC))?,
		};
		let bind = g.bind("comp lay", &p.layout, &[BindingResource::TextureView(&t.view), b.as_entire_binding()]);
		let mut e = g.encoder("comp lay");
		{
			let mut c = e.begin_compute_pass(&Default::default());
			c.set_pipeline(&p.pipe);
			c.set_bind_group(0, &bind, &[]);
			c.dispatch_workgroups(t.w.div_ceil(8), t.h.div_ceil(8), 1);
		}
		g.submit(e);
		*l = Some(b.clone());
		Ok(b)
	}
	/// The kernel for a key; `text` gives everything but the bindings, with `fn main` in it.
	pub fn pipe(&self, name: &str, key: u64, s: Shape, text: impl FnOnce() -> Result<String>) -> Result<Arc<Pipe>> {
		if let Some(p) = self.pipes.lock().get(&key) {
			return Ok(p.clone());
		}
		let mut src = String::from("@group(0) @binding(0) var<storage, read> mats: array<f32>;\n@group(0) @binding(1) var smp: sampler;\n");
		let mut types = vec![storage_ro(), BindingType::Sampler(SamplerBindingType::Filtering)];
		for i in 0..s.tex {
			src += &format!("@group(0) @binding({}) var t{i}: texture_2d<f32>;\n", types.len());
			types.push(BindingType::Texture { sample_type: TextureSampleType::Float { filterable: true }, view_dimension: TextureViewDimension::D2, multisampled: false });
		}
		for i in 0..s.buf {
			src += &format!("@group(0) @binding({}) var<storage, read> b{i}: array<f32>;\n", types.len());
			types.push(storage_ro());
		}
		for (i, f) in s.out.iter().flatten().enumerate() {
			src += &format!("@group(0) @binding({}) var {}: texture_storage_2d<{}, write>;\n", types.len(), ["dst", "dst2"][i], wgsl_format(*f));
			types.push(BindingType::StorageTexture { access: StorageTextureAccess::WriteOnly, format: *f, view_dimension: TextureViewDimension::D2 });
		}
		src += &text()?;
		let m = self.gpu.shader(&format!("comp {name}"), &src).map_err(|e| anyhow!("{e:#}"))?;
		let layout = self.gpu.layout(name, ShaderStages::COMPUTE, &types);
		let pipe = self.gpu.compute(name, &m, "main", &[&layout])?;
		let p = Arc::new(Pipe { pipe, layout });
		let mut l = self.pipes.lock();
		if l.len() > 1500 {
			l.clear();
		}
		l.insert(key, p.clone());
		Ok(p)
	}
}
