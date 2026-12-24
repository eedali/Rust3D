//! One big buffer on the graphics card with all scene data in it: shaders and ray tracing hardware read the same bytes.
use anyhow::{Result, bail};
use r3d_gpu::Gpu;
use r3d_gpu::wgpu::{Buffer, BufferUsages};
use std::collections::BTreeMap;

pub struct Heap {
	pub buf: Buffer,
	/// bumped whenever the buffer was replaced by a bigger one
	pub epoch: u32,
	cap: u32,
	free: BTreeMap<u32, u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Block {
	pub at: u32,
	pub words: u32,
}

const USE: BufferUsages = BufferUsages::STORAGE.union(BufferUsages::BLAS_INPUT).union(BufferUsages::COPY_DST).union(BufferUsages::COPY_SRC);

impl Heap {
	pub fn new(gpu: &Gpu, words: u32) -> Heap {
		// word 0 stays unused, so that an offset of 0 can mean "not there"
		Heap { buf: gpu.buffer("heap", words as u64 * 4, usage(gpu)), epoch: 0, cap: words, free: BTreeMap::from([(6, words - 6)]) }
	}
	pub fn alloc(&mut self, gpu: &Gpu, words: u32) -> Result<Block> {
		// blocks start at multiples of 6 words: positions can be addressed as whole vertices, offsets stay 8-aligned
		let need = words.max(1).next_multiple_of(6);
		if let Some((&at, &n)) = self.free.iter().find(|f| *f.1 >= need) {
			self.free.remove(&at);
			if n > need {
				self.free.insert(at + need, n - need);
			}
			return Ok(Block { at, words: need });
		}
		let tail = self.free.iter().next_back().filter(|f| f.0 + f.1 == self.cap).map(|f| (*f.0, *f.1));
		let start = tail.map_or(self.cap, |t| t.0);
		let start6 = start.next_multiple_of(6);
		let want = (start6 as u64 + need as u64).max(self.cap as u64 * 3 / 2).next_multiple_of(6);
		// buffers are rounded up to 16 bytes, and that must not go over the limit
		let max = (gpu.device.limits().max_storage_buffer_binding_size.min(gpu.device.limits().max_buffer_size).min(u32::MAX as u64) - 16) / 4;
		let want = want.min(max / 6 * 6);
		if want < start6 as u64 + need as u64 {
			bail!("the scene does not fit into the memory of the graphics card");
		}
		let big = gpu.checked("scene memory", || gpu.buffer("heap", want * 4, usage(gpu)))?;
		let mut e = gpu.encoder("grow heap");
		e.copy_buffer_to_buffer(&self.buf, 0, &big, 0, self.cap as u64 * 4);
		gpu.submit(e);
		self.buf = big;
		self.epoch += 1;
		if let Some(t) = tail {
			self.free.remove(&t.0);
		}
		self.free.insert(start6, (want - start6 as u64) as u32);
		self.cap = want as u32;
		self.alloc(gpu, words)
	}
	/// Would the buffer have to grow for this, though it is big already? Then what is not in use should go first.
	pub fn tight(&self, words: u32) -> bool {
		self.cap >= 1 << 26 && !self.free.values().any(|n| *n >= words.max(1).next_multiple_of(6))
	}
	pub fn release(&mut self, b: Block) {
		let (mut at, mut n) = (b.at, b.words);
		if n == 0 {
			return;
		}
		if let Some((&p, &m)) = self.free.range(..at).next_back()
			&& p + m == at
		{
			self.free.remove(&p);
			at = p;
			n += m;
		}
		if let Some(m) = self.free.remove(&(at + n)) {
			n += m;
		}
		self.free.insert(at, n);
	}
	pub fn write(&self, gpu: &Gpu, at: u32, data: &[u32]) {
		if !data.is_empty() {
			gpu.queue.write_buffer(&self.buf, at as u64 * 4, bytemuck::cast_slice(data));
		}
	}
	/// Words in use.
	pub fn used(&self) -> u32 {
		self.cap - self.free.values().sum::<u32>()
	}
}
fn usage(gpu: &Gpu) -> BufferUsages {
	if gpu.ray { USE } else { USE.difference(BufferUsages::BLAS_INPUT) }
}
