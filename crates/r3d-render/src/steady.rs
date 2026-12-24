//! A quiet picture from very few samples while the view or the scene moves: light of earlier pictures is found again where
//! the surfaces went. All of it on the card, a few milliseconds, no waiting.
use crate::kernel::KernelCache;
use crate::tracer::{Session, Tracer};
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use r3d_core::{CameraKind, Lens};
use r3d_gpu::wgpu::{BindGroupLayout, Buffer, BufferUsages, ShaderStages};
use r3d_gpu::{Gpu, storage_ro, storage_rw, uniform_at};
use rustc_hash::FxHashMap;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, Default, PartialEq)]
struct Eye {
	pos: [f32; 3],
	tan: f32,
	x: [f32; 3],
	kind: u32,
	y: [f32; 3],
	pad: u32,
	z: [f32; 3],
	ratio: f32,
	shift: [f32; 2],
	res: [u32; 2],
}
impl Eye {
	fn new(l: &Lens, res: [u32; 2]) -> Eye {
		let ax = |v: glam::Vec4| v.truncate().normalize_or_zero().to_array();
		Eye { pos: l.position().to_array(), tan: l.tan, x: ax(l.matrix.x_axis), kind: (l.kind != CameraKind::Perspective) as u32, y: ax(l.matrix.y_axis), pad: 0, z: ax(-l.matrix.z_axis), ratio: l.ratio, shift: l.shift.to_array(), res }
	}
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, Default)]
struct Settings {
	now: Eye,
	old: Eye,
	k: f32,
	samples: f32,
	cap: f32,
	loose: f32,
	first: u32,
	moved: u32,
	step: u32,
	last: u32,
}
const PIXEL: u64 = 64;

/// The picture before: its light, where its surfaces were, and from where it was seen.
struct Past {
	eye: Eye,
	places: FxHashMap<(u32, u32), Mat4>,
}
pub struct Steady {
	layout: BindGroupLayout,
	kernels: std::sync::Arc<KernelCache>,
	/// light and surfaces: of the pictures before, and of the present one
	hist: [Option<Buffer>; 2],
	work: [Option<Buffer>; 2],
	slim: Option<Buffer>,
	/// the finished pictures
	shown: [Option<Buffer>; 2],
	moves: Option<Buffer>,
	past: Option<Past>,
	now: Option<(u64, Past, bool)>,
	/// what the last call made
	made: (u64, u32),
}

fn room(gpu: &Gpu, b: &mut Option<Buffer>, name: &str, bytes: u64) -> Result<Buffer> {
	if let Some(b) = b.as_ref().filter(|b| b.size() >= bytes) {
		return Ok(b.clone());
	}
	let n = gpu.checked("memory for the quiet picture", || gpu.buffer(name, bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC))?;
	*b = Some(n.clone());
	Ok(n)
}
/// Where every part of the scene is: by object, and by its number among the parts of that object.
fn places(s: &Session) -> FxHashMap<(u32, u32), Mat4> {
	let mut count: FxHashMap<u32, u32> = FxHashMap::default();
	let st = &s.stage;
	let mut out = FxHashMap::with_capacity_and_hasher(st.insts.len(), Default::default());
	for (g, end) in st.groups.iter().zip(st.groups.iter().skip(1).map(|g| g.first as usize).chain([st.insts.len()])) {
		for i in &st.insts[g.first as usize..end] {
			let n = count.entry(i.object).or_default();
			out.insert((i.object, *n), g.motion[0] * Mat4::from_cols_array_2d(&i.local));
			*n += 1;
		}
	}
	out
}

impl Steady {
	pub fn new(gpu: &Gpu) -> Steady {
		let l = gpu.layout("steady", ShaderStages::COMPUTE, &[uniform_at(false), storage_ro(), storage_ro(), storage_rw(), storage_ro(), storage_rw(), storage_ro(), storage_ro(), storage_rw(), storage_rw()]);
		Steady { layout: l, kernels: KernelCache::of(gpu), hist: [None, None], work: [None, None], slim: None, shown: [None, None], moves: None, past: None, now: None, made: (0, 0) }
	}
	/// Forget what was seen: something else is shown now.
	pub fn reset(&mut self) {
		(self.past, self.now) = (None, None);
	}
	/// Quiet picture of what this run has so far: colour times cover, and cover. `run` is another number for every new run,
	/// `lit`: the light or a material may have changed, not only places.
	/// The run must have been started with `Job::guide` and see the whole picture.
	pub fn show(&mut self, t: &Tracer, s: &Session, lens: &Lens, run: u64, lit: bool) -> Result<Buffer> {
		let gpu = &*t.gpu;
		let (w, h) = (s.job.width, s.job.height);
		let n = w as u64 * h as u64;
		if self.made == (run, s.done)
			&& let Some(b) = &self.shown[1]
		{
			return Ok(b.clone());
		}
		if self.now.as_ref().is_none_or(|x| x.0 != run) {
			// what was the present is the past now
			if let Some((_, p, _)) = self.now.take() {
				self.past = Some(p);
				self.hist.swap(0, 1);
				self.shown.swap(0, 1);
			}
			// very many parts: only the view counts
			let places = if s.stage.insts.len() < 30_000 { places(s) } else { FxHashMap::default() };
			let mut moved = false;
			if let Some(p) = &self.past {
				let mut count: FxHashMap<u32, u32> = FxHashMap::default();
				let list: Vec<[[f32; 4]; 3]> = s
					.stage
					.insts
					.iter()
					.map(|i| {
						let k = count.entry(i.object).or_default();
						let key = (i.object, *k);
						*k += 1;
						let m = match (p.places.get(&key), places.get(&key)) {
							(Some(a), Some(b)) if !a.abs_diff_eq(*b, 1e-7) => {
								moved = true;
								*a * b.inverse()
							}
							_ => Mat4::IDENTITY,
						};
						let r = m.transpose();
						[r.x_axis.into(), r.y_axis.into(), r.z_axis.into()]
					})
					.collect();
				if moved {
					let b = room(gpu, &mut self.moves, "moves", (list.len() as u64 * 48).next_power_of_two())?;
					gpu.queue.write_buffer(&b, 0, bytemuck::cast_slice(&list));
				}
			}
			self.now = Some((run, Past { eye: Eye::new(lens, [w, h]), places }, moved));
		}
		let (_, now, moved) = self.now.as_ref().unwrap();
		let (eye, moved) = (now.eye, *moved);
		let fits = self.past.as_ref().filter(|p| self.hist[0].is_some() && lens.kind != CameraKind::Panoramic || p.eye == eye);
		let set = Settings {
			now: eye,
			old: fits.map_or(eye, |p| p.eye),
			k: 1.0 / s.done.max(1) as f32,
			samples: s.done as f32,
			cap: if lit || moved { 24.0 } else { 256.0 },
			loose: if moved { 0.3 } else if lit { 0.8 } else { 0.0 },
			first: fits.is_none() as u32,
			moved: moved as u32,
			step: 1,
			last: 0,
		};
		let old = room(gpu, &mut self.hist[0], "past", n * PIXEL)?;
		let new = room(gpu, &mut self.hist[1], "present", n * PIXEL)?;
		let a = room(gpu, &mut self.work[0], "light a", n * 8)?;
		let b = room(gpu, &mut self.work[1], "light b", n * 8)?;
		let slim = room(gpu, &mut self.slim, "surfaces", n * 8)?;
		let before = room(gpu, &mut self.shown[0], "picture before", n * 16)?;
		let shown = room(gpu, &mut self.shown[1], "picture", n * 16)?;
		let moves = room(gpu, &mut self.moves, "moves", 64)?;
		let kernel = |n: &str| self.kernels.get(gpu, "steady", include_str!("steady.wgsl"), n, &[&self.layout]);
		let (begin, blend, smooth, settle) = (kernel("begin")?, kernel("blend")?, kernel("smoothed")?, kernel("settle")?);
		let mut e = gpu.encoder("steady");
		{
			let mut p = e.begin_compute_pass(&Default::default());
			let mut run = |set: Settings, pipe, from: &Buffer, into: &Buffer| {
				let u = gpu.uniform("steady", &set);
				let all = [&u, t.film(), &old, &new, from, into, &moves, &before, &slim, &shown].map(|b| b.as_entire_binding());
				p.set_pipeline(pipe);
				p.set_bind_group(0, &gpu.bind("steady", &self.layout, &all), &[]);
				p.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
			};
			run(set, &begin, &b, &a);
			run(set, &blend, &a, &b);
			const ROUNDS: [u32; 5] = [1, 2, 4, 8, 1];
			for (i, step) in ROUNDS.into_iter().enumerate() {
				let (x, y) = if i % 2 == 0 { (&b, &a) } else { (&a, &b) };
				run(Settings { step, last: (i + 1 == ROUNDS.len()) as u32, ..set }, &smooth, x, y);
			}
			run(set, &settle, &a, &b);
		}
		gpu.submit(e);
		self.made = (run, s.done);
		Ok(shown)
	}
}
