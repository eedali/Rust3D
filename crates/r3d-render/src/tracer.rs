//! Drives the path tracer: prepares a frame, runs samples, hands back light, albedo and normals.
use crate::kernel::{Defines, KernelCache};
use crate::passes::{Facts, Pass, Wish};
use crate::heap::Block;
use crate::scene::{Below, Group, Prepare, Stage, Store};
use anyhow::{Context, Result, bail};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use r3d_core::{CameraKind, Document, Id, Lens, Object, PixelFilter};
use r3d_eval::{EvalScene, Evaluator, Moment, Options};
use r3d_gpu::wgpu::*;
use r3d_gpu::{Gpu, Readback, storage_ro, storage_rw, uniform_at};
use rayon::prelude::*;
use std::num::NonZeroU32;
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq, Default)]
struct Cam {
	pos: [f32; 3],
	tan: f32,
	x: [f32; 3],
	focus: f32,
	y: [f32; 3],
	aperture: f32,
	z: [f32; 3],
	ratio: f32,
	shift: [f32; 2],
	kind: u32,
	blades: u32,
	turn: f32,
	near: f32,
	slice: u32,
	index: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq, Default)]
pub(crate) struct Globals {
	pub res: [u32; 2],
	pub origin: [u32; 2],
	pub size: [u32; 2],
	pub seed: u32,
	pub depth: u32,
	pub glossy: u32,
	pub diffuse: u32,
	pub trans: u32,
	pub lights: u32,
	pub clamp_d: f32,
	pub clamp_i: f32,
	pub regular: f32,
	pub fill: f32,
	pub eps: f32,
	pub filter_r: f32,
	pub filter_kind: u32,
	pub filter_table: u32,
	pub top: [f32; 3],
	pub tilt: f32,
	pub side: [f32; 3],
	pub halo: f32,
	pub low: [f32; 3],
	pub env_pick: f32,
	pub back: [f32; 3],
	pub env_turn: f32,
	pub env: [f32; 3],
	pub env_tex: u32,
	pub lut: u32,
	pub env_cdf: u32,
	pub env_w: u32,
	pub env_h: u32,
	pub fog: [f32; 3],
	pub fog_g: f32,
	pub emitters: u32,
	pub emitter_count: u32,
	pub emit_pick: f32,
	pub transparent: u32,
	pub vol_start: u32,
	pub vol_world: u32,
	pub vol_far: f32,
	pub world_m: u32,
	pub light_nodes: u32,
	pub middle: u32,
	/// how far given rays look for their surface
	pub reach: f32,
	/// rays leave from the smooth surface instead of the flat triangle
	pub lift: u32,
	pub mist: [f32; 4],
	pub volume: u32,
	/// one over the strength of the filter for later reflections
	pub blur: f32,
	pub more: [u32; 2],
}

/// What to draw and how; the look itself comes from the scene.
#[derive(Clone, Debug)]
pub struct Job {
	pub width: u32,
	pub height: u32,
	/// x, y, width, height from the top left; None = everything
	pub crop: Option<[u32; 4]>,
	pub samples: u32,
	pub frame: f64,
	/// final picture; false = the interactive viewport
	pub final_quality: bool,
	pub camera: Id<Object>,
	/// a lens that belongs to no camera object
	pub lens: Option<Lens>,
	/// time slices of bending meshes
	pub slices: u32,
	/// samples followed in one go
	pub batch: u32,
	/// pictures wanted beside the picture
	pub passes: Option<Wish>,
	/// first rays given one by one instead of coming from the camera
	pub rays: Option<Arc<Rays>>,
	/// keep the surface under every pixel, for `steady`
	pub guide: bool,
	/// other noise for the same picture
	pub grain: u32,
}

/// A ray for every pixel of the region: how light on surfaces is written into textures.
#[derive(Clone, Debug, Default)]
pub struct Rays {
	/// row by row from the top; a direction of zero leaves its pixel empty
	pub list: Vec<Ray>,
	/// how far they look for the surface
	pub reach: f32,
	/// see only these; empty: everything
	pub only: Vec<Id<Object>>,
	/// treat those as catchers of shadow: the alpha of the result is the shadow on them
	pub shadow: bool,
}
/// `right` and `down` lead to the neighbouring pixels, for samples spread over the whole pixel.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Ray {
	pub from: [f32; 3],
	pub to_x: f32,
	pub right: [f32; 3],
	pub to_y: f32,
	pub down: [f32; 3],
	pub to_z: f32,
}
impl Job {
	/// Settings of the active scene for a final frame.
	pub fn of(doc: &Document, frame: f64) -> Job {
		let r = &doc.active_scene().render;
		let k = |v: i32| ((v as i64 * r.scale as i64 / 100).max(1)) as u32;
		Job { width: k(r.width), height: k(r.height), crop: None, samples: r.samples.max(1) as u32, frame, final_quality: true, camera: Id::NONE, lens: None, slices: 32, batch: 8, passes: None, rays: None, guide: false, grain: 0 }
	}
	/// The part of the picture the scene asks for.
	pub fn cut(&mut self, r: &r3d_core::RenderSettings) {
		if r.use_region {
			let (w, h) = (self.width as f32, self.height as f32);
			let x = ((r.region.x * w).round() as u32).min(self.width - 1);
			let y = ((r.region.y * h).round() as u32).min(self.height - 1);
			self.crop = Some([x, y, ((r.region.z * w).round() as u32).clamp(1, self.width - x), ((r.region.w * h).round() as u32).clamp(1, self.height - y)]);
		}
	}
	pub fn region(&self) -> [u32; 4] {
		self.crop.unwrap_or([0, 0, self.width, self.height])
	}
	/// Parts of the picture for a card that cannot hold `most` pixels at once. Each is traced with some `rim` round it,
	/// so that the denoiser does not see its border: what is traced, and the part of that which is kept.
	pub fn tiles(&self, most: u64, rim: u32) -> Vec<([u32; 4], [u32; 4])> {
		let [x, y, w, h] = self.region();
		let side = ((most as f64).sqrt() as u32).saturating_sub(rim * 2).max(64);
		// a wide picture is cut across first; nothing is gained by small tiles
		let (nx, ny) = (w.div_ceil(side), h.div_ceil(side));
		let cut = |at: u32, len: u32, n: u32, i: u32| (at + (len as u64 * i as u64 / n as u64) as u32, at + (len as u64 * (i + 1) as u64 / n as u64) as u32);
		let mut out = Vec::new();
		for j in 0..ny {
			for i in 0..nx {
				let ((a, c), (b, d)) = (cut(x, w, nx, i), cut(y, h, ny, j));
				let (l, t) = (a.saturating_sub(rim).max(x), b.saturating_sub(rim).max(y));
				let (r, u) = ((c + rim).min(x + w), (d + rim).min(y + h));
				out.push(([l, t, r - l, u - t], [a - l, b - t, c - a, d - b]));
			}
		}
		out
	}
}

/// Bytes per pixel on the card.
const FILM: u64 = 48;
/// Sum of samples on the card, and everything needed to add more.
pub struct Session {
	pub job: Job,
	pub stage: Stage,
	groups: [BindGroup; 2],
	batches: Vec<BindGroup>,
	stride: u64,
	pipeline: Arc<ComputePipeline>,
	pub done: u32,
	pub scene: EvalScene,
	extra: Option<Extra>,
}
/// What the passes need: memory, a kernel for what lies under the pixels, and the batches it looks at.
struct Extra {
	aux: Buffer,
	bytes: u64,
	group: BindGroup,
	under: Arc<ComputePipeline>,
	batches: Vec<u32>,
	facts: Arc<Facts>,
	/// the samples write their shares too
	split: bool,
}

#[derive(Default)]
pub struct Layers {
	pub width: usize,
	pub height: usize,
	/// top row first, three floats per pixel
	pub color: Vec<f32>,
	pub albedo: Vec<f32>,
	pub normal: Vec<f32>,
	/// share of the pixel covered by objects
	pub alpha: Vec<f32>,
	/// how far away things are, when passes were asked for: along the view, infinite where nothing is
	pub depth: Option<Vec<f32>>,
	pub more: Vec<Pass>,
}

/// Rows of a picture into another one. `from`: x, y, width, height in the first; `n` numbers per pixel.
pub(crate) fn paste(from: &[f32], width: usize, part: [usize; 4], to: &mut [f32], wide: usize, at: (usize, usize), n: usize) {
	for y in 0..part[3] {
		let (a, b) = (((part[1] + y) * width + part[0]) * n, ((at.1 + y) * wide + at.0) * n);
		to[b..b + part[2] * n].copy_from_slice(&from[a..a + part[2] * n]);
	}
}
impl Layers {
	/// Room for a picture of the same kind.
	pub fn room(&self, w: usize, h: usize) -> Layers {
		let v = |n: usize| vec![0f32; w * h * n];
		let more = self.more.iter().map(|p| Pass { data: vec![if p.name == "Depth" { 1e10 } else { 0.0 }; w * h * p.channels.len()], names: p.names.clone(), name: p.name.clone(), channels: p.channels.clone() }).collect();
		Layers { width: w, height: h, color: v(3), albedo: v(3), normal: v(3), alpha: v(1), depth: self.depth.as_ref().map(|_| vec![f32::INFINITY; w * h]), more }
	}
	/// Put a part of another picture here.
	pub fn paste(&mut self, l: &Layers, part: [usize; 4], at: (usize, usize)) {
		let (from, to) = (l.width, self.width);
		for (a, b, n) in [(&l.color, &mut self.color, 3), (&l.albedo, &mut self.albedo, 3), (&l.normal, &mut self.normal, 3), (&l.alpha, &mut self.alpha, 1)] {
			paste(a, from, part, b, to, at, n);
		}
		if let (Some(a), Some(b)) = (&l.depth, &mut self.depth) {
			paste(a, from, part, b, to, at, 1);
		}
		for (a, b) in l.more.iter().zip(&mut self.more) {
			paste(&a.data, from, part, &mut b.data, to, at, a.channels.len());
			if a.names.as_ref().map_or(0, |n| n.list.len()) > b.names.as_ref().map_or(0, |n| n.list.len()) {
				b.names.clone_from(&a.names);
			}
		}
	}
	/// The whole picture with this as a part of it, black round about.
	pub fn within(self, w: usize, h: usize, x: usize, y: usize) -> Layers {
		let fill = |v: &[f32], n: usize, with: f32| {
			let mut o = vec![with; w * h * n];
			for (i, r) in v.chunks_exact((self.width * n).max(1)).enumerate() {
				let at = ((y + i) * w + x) * n;
				o[at..at + r.len()].copy_from_slice(r);
			}
			o
		};
		let grow = |v: &[f32], n: usize| fill(v, n, 0.0);
		let depth = self.depth.as_ref().map(|d| fill(d, 1, f32::INFINITY));
		let more = self.more.iter().map(|p| Pass { data: fill(&p.data, p.channels.len(), if p.name == "Depth" { 1e10 } else { 0.0 }), ..p.clone() }).collect();
		Layers { width: w, height: h, color: grow(&self.color, 3), albedo: grow(&self.albedo, 3), normal: grow(&self.normal, 3), alpha: grow(&self.alpha, 1), depth, more }
	}
}

pub struct Tracer {
	pub gpu: Arc<Gpu>,
	pub eval: Arc<Evaluator>,
	/// never more pixels than this in one go
	pub most: u64,
	pub store: Store,
	kernels: Arc<KernelCache>,
	layouts: [BindGroupLayout; 2],
	tlas_layouts: Vec<(u32, BindGroupLayout)>,
	resolve_layout: BindGroupLayout,
	aux_layout: BindGroupLayout,
	aux: Option<Buffer>,
	tlas: Vec<Tlas>,
	tlas_size: u32,
	/// without ray tracing hardware: the trees of all moments, and which one each sample takes
	tops: (Block, Buffer),
	insts: Buffer,
	lights: Buffer,
	film: Buffer,
}

/// What a group looks like at a sample.
fn below(g: &Group, i: usize, total: u32) -> &Below {
	&g.blas[i * g.blas.len() / total as usize]
}

impl Tracer {
	/// Pixels that can be traced in one go; larger pictures are made of tiles. Passes take their memory in one piece, too.
	pub fn room(&self, passes: Option<&Wish>) -> u64 {
		let l = self.gpu.device.limits();
		(l.max_storage_buffer_binding_size.min(l.max_buffer_size) / FILM.max(passes.map_or(0, |w| w.words as u64 * 4))).min(self.most)
	}
	pub fn new(gpu: Arc<Gpu>, eval: Arc<Evaluator>) -> Result<Tracer> {
		if !gpu.bindless {
			bail!("this graphics card ({}) cannot give a kernel all pictures of a scene at once, which the path tracer needs", gpu.info.name);
		}
		r3d_nodes::init();
		let cs = ShaderStages::COMPUTE;
		let resolve_layout = gpu.layout("resolve", cs, &[uniform_at(false), storage_ro(), storage_rw()]);
		let store = Store::new(&gpu)?;
		// never empty: a kernel wants room for one record even where the scene has none
		let b = |n| gpu.buffer(n, 512, BufferUsages::STORAGE | BufferUsages::COPY_DST);
		Ok(Tracer { tops: (Block::default(), b("moments")), insts: b("instances"), lights: b("lights"), film: b("film"), layouts: store.layouts.clone(), tlas_layouts: Vec::new(), resolve_layout, aux_layout: gpu.layout("passes", cs, &[storage_rw()]), aux: None, tlas: Vec::new(), tlas_size: 0, kernels: KernelCache::of(&gpu), store, gpu, eval, most: u64::MAX })
	}
	fn tlas_layout(&mut self, n: u32) -> BindGroupLayout {
		if let Some(l) = self.tlas_layouts.iter().find(|l| l.0 == n) {
			return l.1.clone();
		}
		if !self.gpu.ray {
			let l = self.gpu.layout("time", ShaderStages::COMPUTE, &[storage_ro(), storage_rw()]);
			self.tlas_layouts.push((n, l.clone()));
			return l;
		}
		let l = self.gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
			label: Some("time"),
			entries: &[
				BindGroupLayoutEntry { binding: 0, visibility: ShaderStages::COMPUTE, ty: BindingType::AccelerationStructure { vertex_return: false }, count: NonZeroU32::new(n).filter(|_| self.gpu.ray_array) },
				BindGroupLayoutEntry { binding: 1, visibility: ShaderStages::COMPUTE, ty: storage_rw(), count: None },
			],
		});
		self.tlas_layouts.push((n, l.clone()));
		l
	}

	/// Evaluate and upload a frame, ready to sample. Earlier sessions become invalid once the new one has run.
	pub fn start(&mut self, doc: &Document, job: Job) -> Result<Session> {
		let gpu = self.gpu.clone();
		let gpu = &*gpu;
		let r = doc.active_scene().render.clone();
		let o = Options { time: job.frame, render: job.final_quality, aspect: job.width as f32 / job.height as f32, camera: job.camera };
		let t0 = std::time::Instant::now();
		// while somebody watches, meshes on bones are moved by the card
		self.eval.card.store(!job.final_quality && gpu.ray, std::sync::atomic::Ordering::Relaxed);
		let scene = self.eval.scene(doc, &o);
		let spp = job.samples.clamp(1, 1 << 20);
		// without arrays of ray tracing structures a kernel sees one moment only
		let batch = if gpu.ray && !gpu.ray_array { 1 } else { job.batch.clamp(1, 16).min(spp) };
		let total = spp.next_multiple_of(batch);
		// every sample has its own moment, spread evenly over the open shutter; where there are thousands, a few share one
		let fine = total.min(4096);
		let blur = job.final_quality && r.motion_blur && r.shutter > 0.0 && (self.eval.moves(doc) || scene.instances.iter().any(|i| self.eval.flies(i) || i.volume.as_ref().is_some_and(|v| v.flow(1.0).is_some())));
		let times: Vec<f64> = if blur { (0..fine).map(|i| job.frame + r.shutter as f64 * ((i as f64 + 0.5) / fine as f64 - 0.5 + r.shutter_position as f64 * 0.5)).collect() } else { Vec::new() };
		let moments: Vec<Moment> = if blur { self.eval.motion(doc, &times, &o) } else { Vec::new() };
		let t1 = t0.elapsed();
		let mut stage = self.store.prepare(&Prepare { gpu, eval: &self.eval, doc, scene: &scene, moments: &moments, samples: total, options: o, final_quality: job.final_quality, slices: job.slices as usize, eye: job.lens.or(scene.camera).map(|l| l.position()), kernels: &self.kernels, light_groups: job.passes.as_ref().map_or(&[], |w| &w.groups) })?;
		let t2 = t0.elapsed();
		for e in &stage.errors {
			log::warn!("{e}");
		}

		// ---- cameras
		let none = job.rays.is_some().then(|| Lens { kind: CameraKind::Perspective, matrix: glam::Mat4::IDENTITY, tan: 1.0, shift: glam::Vec2::ZERO, focus: 1.0, aperture: 0.0, blades: 0, blade_rotation: 0.0, ratio: 1.0, near: 0.0, far: 1e9, ..Default::default() });
		let lens = |i: usize| job.lens.or_else(|| moments.get(i * moments.len() / total as usize).and_then(|m| m.camera).or(scene.camera)).or(none);
		let align = gpu.device.limits().min_uniform_buffer_offset_alignment as u64;
		let stride = (batch as u64 * size_of::<Cam>() as u64).next_multiple_of(align);
		let count = total / batch;
		let mut cams = vec![0u8; (stride * count as u64) as usize];
		let mut plain = true;
		for i in 0..total as usize {
			let l = lens(i).context("the scene has no camera")?;
			let slice = i * stage.slices as usize / total as usize;
			let kind = match l.kind {
				CameraKind::Perspective => 0,
				CameraKind::Orthographic => 1,
				CameraKind::Panoramic => 2 + l.pano as u32,
			};
			plain &= kind == 0 && l.shift == glam::Vec2::ZERO && l.blades < 3 && l.ratio == 1.0;
			let ax = |v: glam::Vec4| v.truncate().normalize_or_zero().to_array();
			let c = Cam {
				pos: l.position().to_array(),
				tan: l.tan,
				x: ax(l.matrix.x_axis),
				focus: l.focus,
				y: ax(l.matrix.y_axis),
				aperture: l.aperture,
				z: ax(-l.matrix.z_axis),
				ratio: l.ratio,
				shift: l.shift.to_array(),
				kind,
				blades: l.blades.max(0) as u32,
				turn: if l.kind == CameraKind::Panoramic { l.half_fov } else { l.blade_rotation },
				near: l.near,
				slice: slice as u32,
				index: i as u32,
			};
			let at = (i as u64 / batch as u64 * stride) as usize + (i % batch as usize) * size_of::<Cam>();
			cams[at..at + size_of::<Cam>()].copy_from_slice(bytemuck::bytes_of(&c));
		}
		let cams = gpu.buffer_with("cameras", &cams, BufferUsages::UNIFORM);

		// ---- the scene at every moment
		let steps = stage.groups.iter().map(|g| g.motion.len().max(g.blas.len())).max().unwrap_or(1);
		// thousands of moving things: a few moments are enough, and memory stays small
		let steps = if steps > 1 { total.min(((1u64 << 21) / stage.groups.len().max(1) as u64).max(8) as u32) } else { 1 };
		let groups = stage.groups.len().max(1) as u32;
		let middle = |s: usize| ((s as f64 + 0.5) * total as f64 / steps as f64) as usize;
		if !gpu.ray {
			let trees: Vec<Vec<u32>> = (0..steps as usize)
				.into_par_iter()
				.map(|s| {
					let i = middle(s);
					let l: Vec<_> = stage.groups.iter().filter_map(|g| match below(g, i, total) {
						Below::Soft(t) => Some(crate::soft::Placed { tree: *t, place: g.motion[i * g.motion.len() / total as usize], first: g.first, mask: g.mask as u32 }),
						_ => None,
					}).collect();
					crate::soft::moment(&l)
				})
				.collect();
			let words: usize = trees.iter().map(|t| t.len()).sum();
			if (self.tops.0.words as usize) < words {
				self.store.heap.release(self.tops.0);
				self.tops.0 = self.store.alloc(gpu, words as u32)?;
			}
			let starts: Vec<u32> = trees.iter().scan(self.tops.0.at, |a, t| { let s = *a; *a += t.len() as u32; Some(s) }).collect();
			self.store.heap.write(gpu, self.tops.0.at, &trees.concat());
			let table: Vec<u32> = (0..total as u64).map(|i| starts[(i * steps as u64 / total as u64) as usize]).collect();
			keep(gpu, &mut self.tops.1, "moments", bytemuck::cast_slice(&table));
		} else if self.tlas_size < groups || (self.tlas.len() as u32) < steps {
			self.tlas_size = self.tlas_size.max(groups).next_power_of_two();
			let n = steps.max(self.tlas.len() as u32);
			self.tlas = gpu.checked("ray tracing structure", || {
				(0..n)
					.map(|_| gpu.device.create_tlas(&CreateTlasDescriptor { label: Some("moment"), max_instances: self.tlas_size, flags: if job.final_quality { AccelerationStructureFlags::PREFER_FAST_TRACE } else { AccelerationStructureFlags::PREFER_FAST_BUILD }, update_mode: AccelerationStructureUpdateMode::Build }))
					.collect()
			})?;
		}
		let hard = if gpu.ray { steps as usize } else { 0 };
		for (s, t) in self.tlas[..hard].iter_mut().enumerate() {
			// middle of the samples that share this moment
			let i = middle(s);
			let slots = t.get_mut_slice(0..self.tlas_size as usize).unwrap();
			for (k, slot) in slots.iter_mut().enumerate() {
				*slot = stage.groups.get(k).and_then(|g| {
					let m = g.motion[i * g.motion.len() / total as usize];
					match below(g, i, total) {
						Below::Hard(b) => Some(TlasInstance::new(b, crate::scene::rows(m), g.first, g.mask)),
						Below::Soft(_) => None,
					}
				});
			}
		}
		if hard > 0 {
			gpu.checked("ray tracing structure", || {
				let mut e = gpu.encoder("moments");
				e.build_acceleration_structures([], self.tlas[..hard].iter());
				gpu.submit(e);
			})?;
		}

		// ---- buffers
		let filter_table = self.store.filter(gpu, r.filter)?;
		let [x, y, width, height] = job.region();
		if let Some(l) = &job.rays {
			if l.list.len() as u64 != width as u64 * height as u64 {
				bail!("{} rays for {width} x {height} pixels", l.list.len());
			}
			let only: rustc_hash::FxHashSet<u32> = l.only.iter().map(|o| o.idx).collect();
			for i in stage.insts.iter_mut().filter(|i| only.is_empty() || only.contains(&i.object)) {
				i.flags |= 16 | if l.shadow { 2 } else { 0 };
			}
			stage.catcher |= l.shadow;
		}
		keep(gpu, &mut self.insts, "instances", bytemuck::cast_slice(&stage.insts));
		keep(gpu, &mut self.lights, "lights", bytemuck::cast_slice(&[stage.lights.as_slice(), &stage.windows].concat()));
		let film = width as u64 * height as u64 * FILM;
		// given rays lie behind the picture
		let film = if job.guide { film / 3 * 4 } else { film };
		let memory = if job.rays.is_some() { film * 2 } else { film };
		if self.film.size() < memory {
			self.film = gpu.checked("picture memory", || gpu.buffer("film", memory, BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC))?;
		}
		let big = |v: f32| if v > 0.0 { v } else { 1e30 };
		let k = &stage.world;
		let v = |v: Vec3| v.to_array();
		let mist = scene.doc.active_scene().world;
		let mist = scene.doc.worlds.get(mist).map_or([0.0, 1.0, 0.0, 10.0], |w| [w.mist_start, 1.0 / w.mist_depth.max(1e-6), w.mist_falloff as u32 as f32, if w.ao_distance > 0.0 { w.ao_distance } else { 1e9 }]);
		let seed = 1u32.wrapping_add(if r.animate_seed { (job.frame.round() as i64 as u32).wrapping_mul(7919) } else { 0 }).wrapping_add((r.seed as u32).wrapping_mul(104729)).wrapping_add(job.grain.wrapping_mul(15485863));
		let g = Globals {
			res: [job.width, job.height],
			origin: [x, y],
			size: [width, height],
			seed,
			// limits count what happens after the first surface; that one is always lit
			depth: r.max_bounces.max(0) as u32 + 1,
			glossy: r.glossy_bounces.max(0) as u32 + 1,
			diffuse: r.diffuse_bounces.max(0) as u32 + 1,
			trans: r.transmission_bounces.max(0) as u32 + 1,
			volume: r.volume_bounces.max(0) as u32 + 1,
			blur: 1.0 / r.filter_glossy.max(1e-3),
			more: [0; 2],
			lights: stage.lights.len() as u32,
			clamp_d: big(r.clamp_direct),
			clamp_i: big(r.clamp_indirect),
			regular: r.regularize,
			fill: r.ambient_fill,
			eps: r.ray_epsilon,
			filter_r: r.filter_width,
			filter_kind: match r.filter {
				PixelFilter::Tent => 0,
				PixelFilter::Box => 1,
				_ => 2,
			},
			filter_table,
			top: v(k.top),
			tilt: k.tilt,
			side: v(k.side),
			halo: k.halo,
			low: v(k.low),
			env_pick: k.env_pick,
			back: v(k.back),
			env_turn: k.turn,
			env: v(k.env),
			env_tex: k.env_tex.unwrap_or(u32::MAX),
			lut: self.store.lut,
			env_cdf: k.env_cdf,
			env_w: k.env_w,
			env_h: k.env_h,
			fog: v(k.fog),
			fog_g: k.fog_g,
			emitters: stage.emitters,
			emitter_count: stage.emitter_count,
			emit_pick: stage.emit_pick,
			transparent: r.transparent as u32,
			vol_start: stage.vol_start,
			vol_world: stage.vol_world,
			vol_far: stage.reach,
			world_m: k.nodes.unwrap_or(0),
			light_nodes: stage.light_nodes,
			middle: total / 2,
			reach: job.rays.as_ref().map_or(0.0, |r| r.reach),
			lift: r.smooth_shadows as u32,
			mist,
		};
		let globals = gpu.uniform("globals", &g);

		// ---- kernel
		let mut d = Defines::default();
		stage.programs.defines(&mut d);
		let through = if stage.programs.uses & (r3d_nodes::shader::uses::ALPHA | r3d_nodes::shader::uses::EMIT) != 0 { 48u32 } else if stage.catcher { 8 } else { 0 };
		d.set("SOFT", !gpu.ray).set("ONE_TLAS", gpu.ray && !gpu.ray_array).set("BATCH", batch).set("CARDS", stage.cards).set("THROUGH", through).set("RAYS", job.rays.is_some()).set("GUIDE", job.guide && job.rays.is_none()).set("STUDIO", k.studio).set("BACKDROP", k.backdrop).set("ENV", k.env_w > 0);
		d.set("WORLD", k.nodes.is_some()).set("LIGHT_NODES", stage.light_nodes > 0).set("VOLUMES", stage.volumes).set("MEDIA", stage.volumes || k.fog != Vec3::ZERO);
		d.set("NEE", stage.nee).set("LAMPS", stage.lights.len() as u32 > stage.cards).set("EMITTERS", stage.emitter_count > 0 && stage.nee).set("FOG", k.fog != Vec3::ZERO).set("CAMERA_KINDS", !plain).set("CATCHER", stage.catcher).set("HOLDOUT", stage.holdout);
		for (n, on) in [("BLUR", r.filter_glossy > 0.0), ("SOFT_LAMPS", stage.lights.iter().any(|l| l.flags & 4 != 0)), ("OVAL", stage.lights.iter().any(|l| l.flags & 8 != 0)), ("WINDOWS", !stage.windows.is_empty()), ("FLOW", stage.flow)] {
			if on {
				d.set(n, true);
			}
		}
		let textures = stage.programs.uses & r3d_nodes::shader::uses::IMAGES != 0 || k.env_tex.is_some();
		d.set("TEXTURES", if textures { self.store.textures.len().max(1) } else { 0 });
		let wish = job.passes.clone();
		let split = wish.as_ref().is_some_and(|w| w.on_the_way());
		let under = include_str!("passes.wgsl").replace("//AOV_LOOKS\n", &wish.as_ref().map(|w| w.looks()).unwrap_or_default());
		let text = |d: &Defines, passes: bool| stage.programs.source(d, &[&crate::kernel::text("kernel.wgsl", include_str!("kernel.wgsl")), if gpu.ray { "" } else { include_str!("soft.wgsl") }, &crate::kernel::text("media.wgsl", include_str!("media.wgsl")), &crate::kernel::text("lobes.wgsl", include_str!("lobes.wgsl")), if passes { &under } else { "" }]);
		if let Some(w) = wish.as_ref().filter(|w| w.on_the_way()) {
			let world = doc.worlds.get(doc.active_scene().world).map_or(0, |k| w.group(&k.light_group));
			d.set("SPLIT", w.split).set("GROUPS", w.groups.len() as u32).set("GROUPS_AT", w.groups_at).set("CATCH_AT", w.catch).set("WORLD_GROUP", world).set("AUX", w.words).set("CRYPTO", w.crypto).set("AOV", w.aov_at);
		}
		let src = text(&d, split)?;
		let tl = self.tlas_layout(batch);
		let l = [&self.layouts[0], &self.layouts[1], &tl, &self.aux_layout];
		let pipeline = self.kernels.get(gpu, "path tracer", &src, "main", if split { &l } else { &l[..3] })?;
		let extra = match wish {
			None => None,
			Some(w) => {
				d.set("AUX", w.words).set("CRYPTO", w.crypto).set("AOV", w.aov_at);
				if w.moves > 0 {
					d.set("MOVES", w.moves);
				}
				let src = if split && w.moves == 0 { src } else { text(&d, true)? };
				let under = self.kernels.get(gpu, "passes", &src, "under", &l)?;
				let bytes = width as u64 * height as u64 * w.words as u64 * 4;
				if bytes > gpu.device.limits().max_storage_buffer_binding_size {
					bail!("these passes need {} MB in one piece, more than the card allows: ask for fewer passes or a smaller picture", bytes >> 20);
				}
				let aux = match self.aux.take().filter(|b| b.size() >= bytes) {
					Some(b) => b,
					None => gpu.checked("memory for passes", || gpu.buffer("passes", bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC))?,
				};
				self.aux = Some(aux.clone());
				// up to 64 rays, spread over the open shutter, and the batch with its middle
				let n = (64 / batch).clamp(1, count);
				let mid = total / 2 / batch;
				let batches: Vec<u32> = (0..n).map(|i| if i == n / 2 { mid } else { i * count / n }).collect();
				let around = if w.has("motion") && self.eval.moves(doc) { self.eval.motion(doc, &[job.frame - 1.0, job.frame + 1.0], &o) } else { Vec::new() };
				// copies and shapes are looked at in the frames themselves, whole objects by their transforms only
				let anew = scene.instances.iter().any(|i| i.copy != 0 || crate::scene::deformable(&scene.doc, i.object));
				let around: Vec<_> = around.iter().map(|m| crate::passes::Near { moment: m, scene: anew.then(|| self.eval.scene(doc, &Options { time: m.time, ..o })) }).collect();
				let mut facts = Facts::new(w, &scene, lens(total as usize / 2).context("the scene has no camera")?, &around, (&stage.things, &self.eval, &o), (job.width, job.height), (x, y));
				facts.rays = n * batch;
				facts.paths = total;
				let group = gpu.bind("passes", &self.aux_layout, &[aux.as_entire_binding()]);
				Some(Extra { aux, bytes, group, under, batches, facts: Arc::new(facts), split })
			}
		};

		let scene_group = gpu.bind(
			"scene",
			&self.layouts[0],
			&[
				globals.as_entire_binding(),
				BindingResource::Buffer(BufferBinding { buffer: &cams, offset: 0, size: std::num::NonZeroU64::new(batch as u64 * size_of::<Cam>() as u64) }),
				self.store.heap.buf.as_entire_binding(),
				self.insts.as_entire_binding(),
				self.lights.as_entire_binding(),
			],
		);
		let views = self.store.textures.all();
		let pictures = gpu.bind("pictures", &self.layouts[1], &[BindingResource::Sampler(&self.store.textures.linear), BindingResource::Sampler(&self.store.textures.near), BindingResource::TextureViewArray(&views)]);
		let batches = gpu.checked("time", || {
			(0..count)
				.map(|b| {
					if !gpu.ray {
						return gpu.bind("time", &tl, &[self.tops.1.as_entire_binding(), self.film.as_entire_binding()]);
					}
					let set: Vec<&Tlas> = (0..batch).map(|k| &self.tlas[((b * batch + k) as u64 * steps as u64 / total as u64) as usize]).collect();
					gpu.bind("time", &tl, &[if gpu.ray_array { BindingResource::AccelerationStructureArray(&set) } else { BindingResource::AccelerationStructure(set[0]) }, self.film.as_entire_binding()])
				})
				.collect::<Vec<_>>()
		})?;
		let mut e = gpu.encoder("clear");
		e.clear_buffer(&self.film, 0, Some(film));
		if let Some(x) = &extra {
			e.clear_buffer(&x.aux, 0, Some(x.bytes));
		}
		gpu.submit(e);
		if let Some(l) = &job.rays {
			gpu.queue.write_buffer(&self.film, film, bytemuck::cast_slice(&l.list));
		}
		log::debug!(
			"frame {}: evaluate {:.1} ms, scene {:.1} ms, rest {:.1} ms; {} triangles, {} groups, {} moments, {} programs",
			job.frame,
			t1.as_secs_f64() * 1e3,
			(t2 - t1).as_secs_f64() * 1e3,
			(t0.elapsed() - t2).as_secs_f64() * 1e3,
			stage.triangles,
			stage.groups.len(),
			steps,
			stage.programs.uses
		);
		Ok(Session { job: Job { samples: total, batch, ..job }, stage, groups: [scene_group, pictures], batches, stride, pipeline, done: 0, scene, extra })
	}

	/// Follow the next batch of paths. False when the picture has all its samples.
	pub fn step(&self, s: &mut Session) -> Option<SubmissionIndex> {
		if s.done >= s.job.samples {
			return None;
		}
		let b = s.done / s.job.batch;
		let [_, _, w, h] = s.job.region();
		let mut e = self.gpu.encoder("samples");
		{
			let mut p = e.begin_compute_pass(&ComputePassDescriptor { label: Some("samples"), timestamp_writes: None });
			p.set_pipeline(&s.pipeline);
			p.set_bind_group(0, &s.groups[0], &[(b as u64 * s.stride) as u32]);
			p.set_bind_group(1, &s.groups[1], &[]);
			p.set_bind_group(2, &s.batches[b as usize], &[]);
			if let Some(x) = s.extra.as_ref().filter(|x| x.split) {
				p.set_bind_group(3, &x.group, &[]);
			}
			p.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
		}
		s.done += s.job.batch;
		Some(self.gpu.submit(e))
	}
	/// All samples, without ever queueing more than a few batches.
	pub fn run(&self, s: &mut Session, stop: &dyn Fn() -> bool) -> Result<()> {
		self.run_with(s, &mut |_| !stop(), &mut || Ok(()))
	}
	/// `on` hears how many samples are done and says whether to go on; `busy` runs once, when the card has work queued.
	pub fn run_with(&self, s: &mut Session, on: &mut dyn FnMut(u32) -> bool, busy: &mut dyn FnMut() -> Result<()>) -> Result<()> {
		let mut queue = std::collections::VecDeque::new();
		let mut told = false;
		while let Some(i) = self.step(s) {
			queue.push_back(i);
			if queue.len() > 3 || s.done >= s.job.samples {
				if !told {
					told = true;
					busy()?;
				}
				if queue.len() > 3 {
					self.gpu.wait(queue.pop_front())?;
				}
				if !on(s.done.saturating_sub(queue.len() as u32 * s.job.batch)) {
					bail!("stopped");
				}
			}
		}
		Ok(())
	}

	/// Average so far, on its way to main memory.
	pub fn read(&self, s: &Session) -> Result<PendingLayers> {
		const SRC: &str = "
struct P { n: u32, pixels: u32, k: f32, clear: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> film: array<vec4f>;
@group(0) @binding(2) var<storage, read_write> out: array<f32>;
@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3u) {
	let i = id.x + id.y * 65536u; if (i >= p.pixels) { return; }
	let n = p.pixels * 3u;
	for (var l = 0u; l < 3u; l++) { let v = film[i * 3u + l] * p.k; let o = l * n + i * 3u; out[o] = v.x; out[o + 1u] = v.y; out[o + 2u] = v.z; }
	var cover = film[i * 3u].w * p.k; let open = film[i * 3u + 1u].w;
	if (open > 0.) { // shadows on things that are not in the picture
		let k = cover + (1. - cover) * (1. - clamp(film[i * 3u + 2u].w / open, 0., 1.));
		if (p.clear == 0u) { let q = 1. - (k - cover); for (var c = 0u; c < 3u; c++) { out[i * 3u + c] *= q; } }
		cover = k;
	}
	out[n * 3u + i] = cover;
}";
		let gpu = &*self.gpu;
		let [_, _, w, h] = s.job.region();
		let n = w * h;
		let bytes = n as u64 * 40;
		let pipe = self.kernels.get(gpu, "resolve", SRC, "main", &[&self.resolve_layout])?;
		let out = gpu.buffer("layers", bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
		let u = gpu.uniform("resolve", &[s.done, n, (1.0 / s.done.max(1) as f32).to_bits(), s.scene.doc.active_scene().render.transparent as u32]);
		let g = gpu.bind("resolve", &self.resolve_layout, &[u.as_entire_binding(), self.film.as_entire_binding(), out.as_entire_binding()]);
		let mut e = gpu.encoder("resolve");
		{
			let mut p = e.begin_compute_pass(&Default::default());
			p.set_pipeline(&pipe);
			p.set_bind_group(0, &g, &[]);
			let groups = n.div_ceil(256);
			p.dispatch_workgroups(groups.min(256), groups.div_ceil(256), 1);
		}
		if let Some(x) = &s.extra {
			let mut p = e.begin_compute_pass(&ComputePassDescriptor { label: Some("passes"), timestamp_writes: None });
			p.set_pipeline(&x.under);
			for b in &x.batches {
				p.set_bind_group(0, &s.groups[0], &[(*b as u64 * s.stride) as u32]);
				p.set_bind_group(1, &s.groups[1], &[]);
				p.set_bind_group(2, &s.batches[*b as usize], &[]);
				p.set_bind_group(3, &x.group, &[]);
				p.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
			}
		}
		gpu.submit(e);
		let read = gpu.start_read(&out, 0, bytes);
		Ok(PendingLayers { read, w: w as usize, h: h as usize, extra: s.extra.as_ref().map(|x| (gpu.start_read(&x.aux, 0, x.bytes), x.facts.clone())) })
	}
	pub fn film(&self) -> &Buffer {
		&self.film
	}
}
/// Make a buffer hold `data`, growing it when it is too small.
fn keep(gpu: &Gpu, b: &mut Buffer, name: &str, data: &[u8]) {
	if b.size() < data.len() as u64 {
		*b = gpu.buffer(name, (data.len() as u64 * 3 / 2).next_multiple_of(16), BufferUsages::STORAGE | BufferUsages::COPY_DST);
	}
	if !data.is_empty() {
		gpu.queue.write_buffer(b, 0, data);
	}
}

pub struct PendingLayers {
	read: Readback,
	w: usize,
	h: usize,
	extra: Option<(Readback, Arc<Facts>)>,
}
impl PendingLayers {
	pub fn wait(self, gpu: &Gpu) -> Result<Layers> {
		let (w, h) = (self.w, self.h);
		let mut l = self.read.with(gpu, |b| {
			let f: &[f32] = bytemuck::cast_slice(b);
			let n = w * h * 3;
			Layers { width: w, height: h, color: f[..n].to_vec(), albedo: f[n..2 * n].to_vec(), normal: f[2 * n..3 * n].to_vec(), alpha: f[3 * n..3 * n + w * h].to_vec(), depth: None, more: Vec::new() }
		})?;
		if let Some((r, facts)) = self.extra {
			(l.depth, l.more) = r.with(gpu, |b| {
				let a: &[u32] = bytemuck::cast_slice(b);
				(Some(facts.depth(a)), facts.passes(a, &l))
			})?;
		}
		Ok(l)
	}
}
