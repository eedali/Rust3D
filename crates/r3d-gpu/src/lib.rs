//! One graphics device for the whole program: path tracer, viewport, painting, compositing and the interface.
use anyhow::{Context, Result, anyhow, bail};
use bytemuck::Pod;
use parking_lot::Mutex;
use std::borrow::Cow;
use std::sync::mpsc;
use std::sync::{Arc};
pub use wgpu;
use wgpu::*;

pub struct Gpu {
	pub instance: Instance,
	pub adapter: Adapter,
	pub device: Device,
	pub queue: Queue,
	pub info: AdapterInfo,
	/// hardware ray queries are available
	pub ray: bool,
	/// a kernel can see several ray tracing structures at once (not with Metal)
	pub ray_array: bool,
	/// arrays of textures can be indexed freely in shaders
	pub bindless: bool,
	pub timestamps: bool,
	/// No other has it. Devices of two instances may count as equal, so they are no key.
	pub id: u64,
	/// first error nobody was waiting for: it explains why later work fails
	complaint: Arc<Mutex<Option<String>>>,
}

/// Highest number of textures one kernel can see.
pub const MAX_TEXTURES: u32 = 1024;

static SHARED: Mutex<Option<Arc<Gpu>>> = Mutex::new(None);
impl Gpu {
	/// The best graphics card, with everything it offers switched on.
	pub fn new() -> Result<Arc<Gpu>> {
		// for trying how cards without ray tracing hardware do
		pollster::block_on(Self::create(std::env::var_os("R3D_NO_RAY").is_none()))
	}
	/// The same card, as if it had no ray tracing hardware.
	pub fn without_ray() -> Result<Arc<Gpu>> {
		pollster::block_on(Self::create(false))
	}
	/// The smallest is the best. Vulkan first: its ray queries are the best supported ones.
	fn rank(a: &Adapter) -> (u32, bool, bool) {
		let i = a.get_info();
		let kind = match i.device_type {
			DeviceType::DiscreteGpu => 0,
			DeviceType::IntegratedGpu => 1,
			DeviceType::VirtualGpu => 2,
			_ => 3,
		};
		(kind, !a.features().contains(Features::EXPERIMENTAL_RAY_QUERY), i.backend != Backend::Vulkan)
	}
	/// Graphics cards, the best one first, each of them once.
	async fn sorted(instance: &Instance) -> Vec<Adapter> {
		let mut list = instance.enumerate_adapters(Backends::all()).await;
		list.sort_by_key(Self::rank);
		// one card shows up once for every interface
		let mut seen: Vec<AdapterInfo> = Vec::new();
		list.retain(|a| {
			let i = a.get_info();
			let twin = |o: &AdapterInfo| o.backend != i.backend && (o.vendor, o.device) == (i.vendor, i.device) && (o.device_pci_bus_id == i.device_pci_bus_id || o.device_pci_bus_id.is_empty() || i.device_pci_bus_id.is_empty());
			let new = !seen.iter().any(twin);
			seen.push(i);
			new
		});
		list
	}
	/// The graphics cards of this computer; `R3D_GPU` picks one by its place here or by a part of its name.
	pub fn cards() -> Vec<AdapterInfo> {
		// asking takes seconds while the computer has much to do, and the answer stays the same
		static KNOWN: std::sync::OnceLock<Vec<AdapterInfo>> = std::sync::OnceLock::new();
		let ask = || {
			let mut desc = InstanceDescriptor::new_without_display_handle();
			desc.backends = Backends::from_env().unwrap_or(Backends::VULKAN | Backends::DX12 | Backends::METAL);
			desc.flags = InstanceFlags::empty();
			pollster::block_on(Self::sorted(&Instance::new(desc))).iter().map(|a| a.get_info()).collect()
		};
		KNOWN.get_or_init(ask).clone()
	}
	async fn create(ray: bool) -> Result<Arc<Gpu>> {
		let open = |b: Backends| {
			let mut desc = InstanceDescriptor::new_without_display_handle();
			desc.backends = b;
			if !cfg!(debug_assertions) || std::env::var_os("R3D_GPU_DEBUG").is_none() {
				desc.flags = InstanceFlags::empty();
			}
			Instance::new(desc)
		};
		let all = Backends::from_env().unwrap_or(Backends::VULKAN | Backends::DX12 | Backends::METAL);
		let (instance, adapter) = match std::env::var("R3D_GPU").ok().filter(|v| !v.trim().is_empty()) {
			None => {
				// Only where Vulkan offers less are the others asked, because asking alone opens the card once more, which takes
				// seconds on a busy machine
				let mut best: Option<(Instance, Adapter)> = None;
				for b in [all - Backends::DX12, all & Backends::DX12].into_iter().filter(|b| !b.is_empty()) {
					let instance = open(b);
					let found = Self::sorted(&instance).await.into_iter().next();
					if let Some(a) = found.filter(|a| best.as_ref().is_none_or(|b| Self::rank(a) < Self::rank(&b.1))) {
						best = Some((instance, a));
					}
					if best.as_ref().is_some_and(|b| Self::rank(&b.1) <= (0, false, true)) {
						break;
					}
				}
				best.context("no graphics card found")?
			}
			Some(w) => {
				let instance = open(all);
				let list = Self::sorted(&instance).await;
				let names: Vec<String> = list.iter().map(|a| a.get_info().name).collect();
				let i = w.trim().parse::<usize>().ok().or_else(|| names.iter().position(|n| n.to_lowercase().contains(&w.trim().to_lowercase())));
				let there = names.iter().enumerate().map(|(i, n)| format!("{i} {n}")).collect::<Vec<_>>().join(", ");
				let a = i.and_then(|i| list.into_iter().nth(i)).with_context(|| format!("no graphics card '{w}' (R3D_GPU); there are: {there}"))?;
				(instance, a)
			}
		};
		let info = adapter.get_info();
		let have = adapter.features();
		let want = Features::EXPERIMENTAL_RAY_QUERY
			| Features::ACCELERATION_STRUCTURE_BINDING_ARRAY
			| Features::TEXTURE_BINDING_ARRAY
			| Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING
			| Features::PARTIALLY_BOUND_BINDING_ARRAY
			| Features::TIMESTAMP_QUERY
			| Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
			| Features::FLOAT32_FILTERABLE
			| Features::FLOAT32_BLENDABLE
			| Features::SUBGROUP
			| Features::SHADER_F16
			| Features::POLYGON_MODE_LINE
			| Features::MULTI_DRAW_INDIRECT_COUNT
			| Features::INDIRECT_FIRST_INSTANCE
			| Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
			| Features::TEXTURE_COMPRESSION_BC
			| Features::DEPTH_CLIP_CONTROL
			| Features::DUAL_SOURCE_BLENDING
			| Features::PIPELINE_CACHE;
		let want = if !ray { want - Features::EXPERIMENTAL_RAY_QUERY - Features::ACCELERATION_STRUCTURE_BINDING_ARRAY } else { want };
		let on = have & want;
		#[allow(unsafe_code)]
		let (device, queue) = adapter
			.request_device(&DeviceDescriptor {
				label: Some("r3d"),
				required_features: on,
				required_limits: adapter.limits(),
				// SAFETY: ray queries are only used from our own shaders, which follow the rules of the interface
				experimental_features: unsafe { ExperimentalFeatures::enabled() },
				memory_hints: MemoryHints::Performance,
				trace: Trace::Off,
			})
			.await?;
		let complaint = Arc::new(Mutex::new(None));
		let c = complaint.clone();
		device.on_uncaptured_error(Arc::new(move |e: Error| {
			log::error!("gpu: {}", explain(&e));
			c.lock().get_or_insert_with(|| explain(&e));
		}));
		let ray = on.contains(Features::EXPERIMENTAL_RAY_QUERY);
		let ray_array = on.contains(Features::EXPERIMENTAL_RAY_QUERY | Features::ACCELERATION_STRUCTURE_BINDING_ARRAY);
		let bindless = on.contains(Features::TEXTURE_BINDING_ARRAY | Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING | Features::PARTIALLY_BOUND_BINDING_ARRAY);
		let timestamps = on.contains(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
		log::info!("{} ({:?}), ray queries {ray}, bindless {bindless}", info.name, info.backend);
		static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
		let id = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		Ok(Arc::new(Gpu { instance, adapter, device, queue, info, ray, ray_array, bindless, timestamps, id, complaint }))
	}
	/// Device shared by everything in this process that has no window of its own.
	pub fn shared() -> Result<Arc<Gpu>> {
		let mut g = SHARED.lock();
		match &*g {
			Some(g) => Ok(g.clone()),
			None => Ok(g.insert(Gpu::new()?).clone()),
		}
	}
	/// From now on this is the shared one: a window lends its own.
	pub fn share(self: &Arc<Gpu>) {
		*SHARED.lock() = Some(self.clone());
	}

	/// Compile WGSL. Errors come back with the lines they point at instead of ending the program.
	/// The code is generated by us, so the slow run-time checks for hostile shaders are left out.
	pub fn shader(&self, label: &str, wgsl: &str) -> Result<ShaderModule> {
		let dump = std::env::var_os("R3D_DUMP_SHADER");
		if let Some(p) = dump.as_ref().map(std::path::PathBuf::from).filter(|p| p.is_dir()) {
			let _ = std::fs::write(p.join(format!("{label}.wgsl")), wgsl);
		}
		let scope = self.device.push_error_scope(ErrorFilter::Validation);
		let desc = ShaderModuleDescriptor { label: Some(label), source: ShaderSource::Wgsl(Cow::Borrowed(wgsl)) };
		// SAFETY: every loop in our shaders is bounded and ray queries are initialised before use
		#[allow(unsafe_code)]
		let m = unsafe { self.device.create_shader_module_trusted(desc, ShaderRuntimeChecks::unchecked()) };
		match pollster::block_on(scope.pop()) {
			None => Ok(m),
			Some(e) => {
				if let Some(p) = dump {
					let _ = std::fs::write(p, wgsl);
				}
				bail!("shader {label}: {e}")
			}
		}
	}
	pub fn compute(&self, label: &str, module: &ShaderModule, entry: &str, layouts: &[&BindGroupLayout]) -> Result<ComputePipeline> {
		let scope = self.device.push_error_scope(ErrorFilter::Validation);
		let l: Vec<_> = layouts.iter().map(|l| Some(*l)).collect();
		let layout = self.device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &l, immediate_size: 0 });
		let p = self.device.create_compute_pipeline(&ComputePipelineDescriptor {
			label: Some(label),
			layout: Some(&layout),
			module,
			entry_point: Some(entry),
			compilation_options: PipelineCompilationOptions { zero_initialize_workgroup_memory: false, ..Default::default() },
			cache: None,
		});
		match pollster::block_on(scope.pop()) {
			None => Ok(p),
			Some(e) => bail!("pipeline {label}: {}", explain(&e)),
		}
	}
	/// Run `f` and turn any validation error into an `Err`.
	pub fn checked<T>(&self, what: &str, f: impl FnOnce() -> T) -> Result<T> {
		let scope = self.device.push_error_scope(ErrorFilter::Validation);
		let oom = self.device.push_error_scope(ErrorFilter::OutOfMemory);
		let t = f();
		if pollster::block_on(oom.pop()).is_some() {
			bail!("{what}: the graphics card is out of memory");
		}
		match pollster::block_on(scope.pop()) {
			None => Ok(t),
			Some(e) => bail!("{what}: {}", explain(&e)),
		}
	}

	pub fn buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Buffer {
		self.device.create_buffer(&BufferDescriptor { label: Some(label), size: size.max(16).next_multiple_of(16), usage, mapped_at_creation: false })
	}
	pub fn buffer_with<T: Pod>(&self, label: &str, data: &[T], usage: BufferUsages) -> Buffer {
		let b: &[u8] = bytemuck::cast_slice(data);
		let buf = self.buffer(label, b.len() as u64, usage | BufferUsages::COPY_DST);
		if !b.is_empty() {
			self.queue.write_buffer(&buf, 0, b);
		}
		buf
	}
	pub fn storage<T: Pod>(&self, label: &str, data: &[T]) -> Buffer {
		self.buffer_with(label, data, BufferUsages::STORAGE)
	}
	pub fn uniform<T: Pod>(&self, label: &str, data: &T) -> Buffer {
		self.buffer_with(label, std::slice::from_ref(data), BufferUsages::UNIFORM)
	}
	/// Wait for a mapped copy of a buffer. Give the encoder that holds the copy to `submit` first.
	pub fn read<T: Pod>(&self, src: &Buffer, offset: u64, bytes: u64) -> Result<Vec<T>> {
		let r = self.start_read(src, offset, bytes);
		r.wait(self)
	}
	/// Begin copying a buffer to main memory; `Readback::wait` hands it over. Several can be under way.
	pub fn start_read(&self, src: &Buffer, offset: u64, bytes: u64) -> Readback {
		let staging = self.buffer("readback", bytes, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
		let mut e = self.encoder("readback");
		e.copy_buffer_to_buffer(src, offset, &staging, 0, bytes);
		let index = self.queue.submit([e.finish()]);
		Readback::new(staging, bytes, index)
	}
	pub fn encoder(&self, label: &str) -> CommandEncoder {
		self.device.create_command_encoder(&CommandEncoderDescriptor { label: Some(label) })
	}
	pub fn submit(&self, e: CommandEncoder) -> SubmissionIndex {
		self.queue.submit([e.finish()])
	}
	/// Hand in the building of structures that others are made of next. wgpu 30 has no barrier for these with Metal: what is
	/// built or traced from them too early misses them, so there they are waited for.
	pub fn submit_structures(&self, e: CommandEncoder) -> Result<()> {
		let i = self.submit(e);
		if self.info.backend == Backend::Metal { self.wait(Some(i)) } else { Ok(()) }
	}
	/// Block until everything handed in so far (or up to `index`) is done.
	pub fn wait(&self, index: Option<SubmissionIndex>) -> Result<()> {
		let done = self.device.poll(PollType::Wait { submission_index: index, timeout: None });
		// work that was refused leaves a black picture behind and nothing else that would show it
		match (self.complaint(), done) {
			(Some(c), _) => Err(anyhow!("the graphics card refused the work: {c}")),
			(None, Err(e)) => Err(anyhow!("the graphics card stopped answering: {e}")),
			_ => Ok(()),
		}
	}
	/// What the card has refused since somebody asked.
	pub fn complaint(&self) -> Option<String> {
		self.complaint.lock().take()
	}
	pub fn bind(&self, label: &str, layout: &BindGroupLayout, res: &[BindingResource<'_>]) -> BindGroup {
		let entries: Vec<_> = res.iter().enumerate().map(|(i, r)| BindGroupEntry { binding: i as u32, resource: r.clone() }).collect();
		self.device.create_bind_group(&BindGroupDescriptor { label: Some(label), layout, entries: &entries })
	}
	pub fn layout(&self, label: &str, vis: ShaderStages, types: &[BindingType]) -> BindGroupLayout {
		let entries: Vec<_> = types.iter().enumerate().map(|(i, t)| BindGroupLayoutEntry { binding: i as u32, visibility: vis, ty: *t, count: None }).collect();
		self.device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: Some(label), entries: &entries })
	}
	/// A 2D texture filled from memory.
	pub fn texture(&self, label: &str, w: u32, h: u32, format: TextureFormat, usage: TextureUsages, data: Option<&[u8]>) -> Texture {
		let size = Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 };
		let t = self.device.create_texture(&TextureDescriptor { label: Some(label), size, mip_level_count: 1, sample_count: 1, dimension: TextureDimension::D2, format, usage: usage | TextureUsages::COPY_DST, view_formats: &[] });
		if let Some(d) = data {
			let bpp = format.block_copy_size(None).unwrap_or(4);
			self.queue.write_texture(t.as_image_copy(), d, TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) }, size);
		}
		t
	}
	/// Pixels of a texture, tightly packed.
	pub fn read_texture(&self, t: &Texture) -> Result<Vec<u8>> {
		let (w, h) = (t.width(), t.height());
		let bpp = t.format().block_copy_size(None).unwrap_or(4);
		let row = (w * bpp).next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT);
		let staging = self.buffer("texture readback", row as u64 * h as u64, BufferUsages::COPY_DST | BufferUsages::MAP_READ);
		let mut e = self.encoder("texture readback");
		e.copy_texture_to_buffer(t.as_image_copy(), TexelCopyBufferInfo { buffer: &staging, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } }, t.size());
		let i = self.submit(e);
		let raw: Vec<u8> = Readback::new(staging, row as u64 * h as u64, i).wait(self)?;
		if row == w * bpp {
			return Ok(raw);
		}
		Ok(raw.chunks_exact(row as usize).flat_map(|r| &r[..(w * bpp) as usize]).copied().collect())
	}
}

/// The whole story of an error, not only its title.
fn explain(e: &Error) -> String {
	match e {
		Error::Validation { description, .. } | Error::Internal { description, .. } => description.trim().to_string(),
		Error::OutOfMemory { .. } => "out of memory".into(),
	}
}

pub struct Readback {
	buf: Buffer,
	bytes: u64,
	index: SubmissionIndex,
	done: mpsc::Receiver<Result<(), BufferAsyncError>>,
}
impl Readback {
	fn new(buf: Buffer, bytes: u64, index: SubmissionIndex) -> Self {
		let (tx, done) = mpsc::channel();
		buf.slice(..).map_async(MapMode::Read, move |r| {
			let _ = tx.send(r);
		});
		Readback { buf, bytes, index, done }
	}
	pub fn wait<T: Pod>(self, gpu: &Gpu) -> Result<Vec<T>> {
		self.with(gpu, |b| bytemuck::allocation::pod_collect_to_vec(b))
	}
	/// Look at the bytes without copying them first.
	pub fn with<R>(self, gpu: &Gpu, f: impl FnOnce(&[u8]) -> R) -> Result<R> {
		gpu.wait(Some(self.index))?;
		self.done.recv().context("readback was dropped")??;
		let r = {
			let v = self.buf.slice(..self.bytes).get_mapped_range().map_err(|e| anyhow!("{e}"))?;
			f(&v)
		};
		self.buf.unmap();
		Ok(r)
	}
}

pub const fn storage_ro() -> BindingType {
	BindingType::Buffer { ty: BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }
}
pub const fn storage_rw() -> BindingType {
	BindingType::Buffer { ty: BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }
}
pub const fn uniform_at(dynamic: bool) -> BindingType {
	BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None }
}
