//! Works a flat graph out on the card. Neighbours that go pixel by pixel become one kernel; whatever was made before and
//! has not changed is taken from the shelf.
use super::card::{ARENA, Card, Fmt, Shape, Tex};
use super::flat::{In, Note, Op, hash_of};
use super::{Inputs, kinds};
use anyhow::{Context, Result, anyhow, bail};
use bytemuck::cast_slice;
use glam::{Vec3, Vec4};
use r3d_core::defs::SocketKind as K;
use r3d_core::{Link, Node, NodeTree, TreeKind, Value};
use r3d_nodes::shader::{self, Ctx, Options, Ty};
use r3d_nodes::field;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use wgpu::*;

/// Numbers before those of the nodes: size of the canvas, the frame of the camera in it, pixel sizes, time.
pub(crate) const HEAD: usize = 16;
const TEXTURES: u32 = 1 << 24;
/// textures of one kernel; more would only cost
const SLOTS: usize = 14;

struct Kept {
	tex: Arc<Tex>,
	used: u64,
}
/// Pictures of earlier runs by the number of what they show.
#[derive(Default)]
pub(crate) struct Shelf {
	kept: FxHashMap<u64, Kept>,
	run: u64,
}
impl Shelf {
	pub fn tidy(&mut self, limit: u64) {
		self.run += 1;
		let total: u64 = self.kept.values().map(|k| k.tex.bytes()).sum();
		if total > limit {
			let now = self.run;
			self.kept.retain(|_, k| k.used + 1 >= now);
		}
		// still too much: the oldest first
		let mut l: Vec<(u64, u64, u64)> = self.kept.iter().map(|(k, v)| (v.used, *k, v.tex.bytes())).collect();
		let mut total: u64 = l.iter().map(|x| x.2).sum();
		l.sort_unstable();
		for (_, k, b) in l {
			if total <= limit * 2 {
				break;
			}
			self.kept.remove(&k);
			total -= b;
		}
	}
	pub fn clear(&mut self) {
		self.kept.clear();
	}
	pub fn len(&self) -> usize {
		self.kept.len()
	}
}

pub struct Exec<'a> {
	pub i: &'a Inputs<'a>,
	pub ops: &'a [Op],
	card: &'a Card,
	shelf: &'a mut Shelf,
	enc: Option<CommandEncoder>,
	arena: Vec<u8>,
	pub notes: Vec<Note>,
	/// pictures that need a kernel of their own
	root: Vec<bool>,
	/// how many operations still want an operation's pictures
	users: Vec<u32>,
	ones: FxHashMap<(usize, String), [f32; 4]>,
	head: [f32; HEAD],
	/// kernels run, for tests and curiosity
	pub kernels: usize,
}

impl<'a> Exec<'a> {
	/// `apart`: every node gets a picture of its own.
	pub(crate) fn new(i: &'a Inputs<'a>, ops: &'a [Op], card: &'a Card, shelf: &'a mut Shelf, sinks: &[usize], apart: bool) -> Exec<'a> {
		let (root, users) = plan(ops, sinks, apart);
		let (r, full) = (i.rect, i.full);
		let head = [i.size.0 as f32, i.size.1 as f32, r[0], r[1], r[2], r[3], r[2] / 1920.0, r[2] / full.0.max(1) as f32, i.frame as f32, (i.frame / i.fps.max(1e-6)) as f32, r[2] / r[3].max(1e-6), 0.0, 0.0, 0.0, 0.0, 0.0];
		Exec { i, ops, card, shelf, enc: None, arena: Vec::new(), notes: Vec::new(), root, users, ones: FxHashMap::default(), head, kernels: 0 }
	}
	pub fn gpu(&self) -> &Arc<r3d_gpu::Gpu> {
		&self.card.gpu
	}
	pub fn note(&mut self, op: usize, text: impl Into<String>) {
		let o = &self.ops[op];
		let n = Note { node: o.name.clone(), id: (o.path.to_vec(), o.node.id), text: text.into(), error: false };
		if !self.notes.contains(&n) {
			self.notes.push(n);
		}
	}
	/// Pixels of the canvas for a length the user wrote at a node.
	pub fn px(&self, op: usize, v: f32) -> f32 {
		v * self.head[if self.ops[op].def.prop("relative").is_none() || self.ops[op].pb("relative") { 6 } else { 7 }]
	}

	// ---- pictures
	pub fn tex(&self, w: u32, h: u32, f: Fmt) -> Result<Arc<Tex>> {
		self.card.tex(w, h, f.on(self.i.precise))
	}
	pub fn canvas(&self, f: Fmt) -> Result<Arc<Tex>> {
		self.tex(self.i.size.0, self.i.size.1, f)
	}
	fn room(&mut self, floats: usize) -> Result<u64> {
		let align = self.card.gpu.device.limits().min_storage_buffer_offset_alignment as usize;
		let at = self.arena.len().next_multiple_of(align);
		if (at + floats * 4) as u64 > ARENA {
			self.flush()?;
			if (floats * 4) as u64 > ARENA {
				bail!("a node has too many numbers");
			}
			return Ok(0);
		}
		self.arena.resize(at, 0);
		Ok(at as u64)
	}
	/// Hand everything so far to the card.
	pub fn flush(&mut self) -> Result<()> {
		if let Some(e) = self.enc.take() {
			self.card.gpu.queue.write_buffer(&self.card.arena, 0, &self.arena);
			self.card.gpu.submit(e);
		}
		self.arena.clear();
		Ok(())
	}
	/// Fill a picture from memory. Work that was handed in before must be on its way first.
	pub fn write(&mut self, t: &Tex, bytes: &[u8]) {
		// the queue writes before the next submission: nothing in the open encoder may use the old contents
		let _ = self.flush();
		let bpp = t.format().block_copy_size(None).unwrap_or(16);
		self.card.gpu.queue.write_texture(t.tex.as_image_copy(), bytes, TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t.w * bpp), rows_per_image: Some(t.h) }, t.tex.size());
	}
	pub fn read(&mut self, t: &Tex) -> Result<Vec<[f32; 4]>> {
		self.flush()?;
		super::read(&self.card.gpu, t)
	}
	pub fn encoder(&mut self) -> &mut CommandEncoder {
		let g = &self.card.gpu;
		self.enc.get_or_insert_with(|| g.encoder("compositor"))
	}
	/// Run a piece of the library that has a `main`: numbers in `mats`, pictures `t0`.., buffers `b0`.., into `dst` (and `dst2`).
	pub fn run(&mut self, piece: &str, nums: &[f32], src: &[&Tex], out: &[&Tex]) -> Result<()> {
		self.run_with(piece, nums, src, &[], out, None)
	}
	pub fn run_with(&mut self, piece: &str, nums: &[f32], src: &[&Tex], bufs: &[&Buffer], out: &[&Tex], groups: Option<[u32; 2]>) -> Result<()> {
		let shape = Shape { tex: src.len(), buf: bufs.len(), out: [out.first().map(|t| t.format()), out.get(1).map(|t| t.format())] };
		let mut h = FxHasher::default();
		(1u8, piece, shape).hash(&mut h);
		let p = self.card.pipe(piece, h.finish(), shape, || {
			// `name#N = 512u` gives a piece its constants
			let mut w = piece.split('#');
			let name = w.next().unwrap_or_default();
			let consts: String = w.map(|c| format!("const {c};\n")).collect();
			Ok(format!("{consts}{COMMON}\n{}", shader::library([name.to_string(), "mixh".into(), "c_tap".into()])?))
		})?;
		self.dispatch(piece, &p, nums, src, bufs, out, groups)
	}
	fn dispatch(&mut self, name: &str, p: &super::card::Pipe, nums: &[f32], src: &[&Tex], bufs: &[&Buffer], out: &[&Tex], groups: Option<[u32; 2]>) -> Result<()> {
		let n = nums.len().max(4).next_multiple_of(4);
		let at = self.room(n)?;
		self.arena.extend_from_slice(cast_slice(nums));
		self.arena.resize(at as usize + n * 4, 0);
		let mut res = vec![
			BindingResource::Buffer(BufferBinding { buffer: &self.card.arena, offset: at, size: std::num::NonZeroU64::new(n as u64 * 4) }),
			BindingResource::Sampler(&self.card.smp),
		];
		res.extend(src.iter().map(|t| BindingResource::TextureView(&t.view)));
		res.extend(bufs.iter().map(|b| b.as_entire_binding()));
		res.extend(out.iter().map(|t| BindingResource::TextureView(&t.view)));
		let b = self.card.gpu.bind(name, &p.layout, &res);
		let g = groups.unwrap_or_else(|| out.first().map_or([1, 1], |t| [t.w.div_ceil(8), t.h.div_ceil(8)]));
		let mut c = self.encoder().begin_compute_pass(&ComputePassDescriptor { label: Some(name), timestamp_writes: None });
		c.set_pipeline(&p.pipe);
		c.set_bind_group(0, &b, &[]);
		c.dispatch_workgroups(g[0], g[1], 1);
		drop(c);
		self.kernels += 1;
		Ok(())
	}

	// ---- values
	/// The picture at a socket as large as the canvas, even when it is one value.
	pub fn whole(&mut self, op: usize, socket: &str) -> Result<Arc<Tex>> {
		let t = self.pic(op, socket)?;
		if (t.w, t.h) == self.i.size {
			return Ok(t);
		}
		let d = self.canvas(match self.ops[op].socket(socket) {
			K::Float | K::Int | K::Bool => Fmt::Num,
			K::Color => Fmt::Color,
			_ => Fmt::Full,
		})?;
		let v = self.one(op, socket)?;
		self.run("cw_fill", &v, &[], &[&d])?;
		Ok(d)
	}
	/// Does anything ask for this output?
	pub fn wanted(&self, op: usize, out: &str) -> bool {
		self.ops.iter().any(|o| o.ins.values().any(|v| matches!(v, In::From(i, s) if *i == op && s == out)))
	}
	/// Is there a picture at this socket, and not one value for all?
	pub fn varies(&self, op: usize, socket: &str) -> bool {
		matches!(self.ops[op].input(socket), In::From(i, _) if !self.ops[*i].uniform)
	}
	pub fn num(&mut self, op: usize, socket: &str) -> Result<f32> {
		let v = self.one(op, socket)?;
		Ok(match self.ops[op].socket(socket) {
			K::Color => Vec3::new(v[0], v[1], v[2]).dot(LUMA),
			_ => v[0],
		})
	}
	/// The one value at a socket, in the kind of that socket. Of a picture the pixel in the middle, with a note.
	pub fn one(&mut self, op: usize, socket: &str) -> Result<[f32; 4]> {
		let want = self.ops[op].socket(socket);
		match self.ops[op].input(socket).clone() {
			In::Nothing => Ok([0.0; 4]),
			In::Value(v) => Ok(four(&v, want)),
			In::From(i, o) => {
				let have = self.ops[i].output(&o);
				let v = if self.ops[i].uniform {
					self.fold(i, &o)?
				} else {
					let t = self.picture(i, &o)?;
					if t.w * t.h > 1 {
						self.note(op, format!("'{socket}' takes one value for the whole picture: the middle of it is used"));
					}
					self.middle(&t)?
				};
				Ok(convert(v, have, want))
			}
		}
	}
	fn middle(&mut self, t: &Arc<Tex>) -> Result<[f32; 4]> {
		let d = self.card.tex(1, 1, TextureFormat::Rgba32Float)?;
		self.run("cw_at", &[(t.w / 2) as f32, (t.h / 2) as f32], &[t], &[&d])?;
		self.flush()?;
		let b = self.card.gpu.read_texture(&d.tex)?;
		Ok(bytemuck::pod_read_unaligned(&b[..16]))
	}
	/// Value of an operation that is the same everywhere.
	fn fold(&mut self, op: usize, out: &str) -> Result<[f32; 4]> {
		let k = (op, out.to_string());
		if let Some(v) = self.ones.get(&k) {
			return Ok(*v);
		}
		let (tree, _) = self.gather(op, true)?;
		let v = if tree.nodes.iter().all(|n| field::registered(&n.kind)) {
			let mut r = field::Run::new(self.i.doc, &tree, FxHashMap::default(), &());
			let v = r.output(op as u32 + 1, out)?;
			match v {
				field::Val::Field(f) => {
					let c = field::eval::<Vec4>(&field::Nothing(1), &f.to(field::Kind::Color)).at(0);
					// a number is not a grey
					if matches!(self.ops[op].output(out), K::Float | K::Int | K::Bool) { [f.to(field::Kind::Float).fixed_as::<f32>().unwrap_or(c.x), 0.0, 0.0, 1.0] } else { c.to_array() }
				}
				_ => bail!("'{}' gives nothing that can be shown", self.ops[op].name),
			}
		} else {
			let d = self.card.tex(1, 1, TextureFormat::Rgba32Float)?;
			self.kernel(op, out, &d)?;
			self.flush()?;
			let b = self.card.gpu.read_texture(&d.tex)?;
			bytemuck::pod_read_unaligned(&b[..16])
		};
		self.ones.insert(k, v);
		Ok(v)
	}
	/// The picture at a socket, in the kind of the socket. One value becomes a picture of one pixel.
	pub fn pic(&mut self, op: usize, socket: &str) -> Result<Arc<Tex>> {
		let want = self.ops[op].socket(socket);
		match self.ops[op].input(socket).clone() {
			In::From(i, o) if !self.ops[i].uniform => {
				let t = self.picture(i, &o)?;
				let have = self.ops[i].output(&o);
				let mode = match (have, want) {
					(K::Float | K::Int | K::Bool, K::Color | K::Vector) => 0.0,
					(K::Color, K::Float | K::Int | K::Bool) => 1.0,
					(K::Vector, K::Float | K::Int | K::Bool) => 2.0,
					_ => return Ok(t),
				};
				let mut h = FxHasher::default();
				(self.ops[i].key, &o, mode as u32, "as").hash(&mut h);
				self.kept(h.finish(), |x| {
					let d = x.tex(t.w, t.h, if mode == 0.0 { Fmt::Color } else { Fmt::Num })?;
					x.run("cw_as", &[mode], &[&t], &[&d])?;
					Ok(d)
				})
			}
			_ => {
				let v = self.one(op, socket)?;
				let t = self.card.tex(1, 1, TextureFormat::Rgba32Float)?;
				self.run("cw_fill", &v, &[], &[&t])?;
				Ok(t)
			}
		}
	}
	/// A picture by its number: from the shelf, or made now.
	pub fn kept(&mut self, key: u64, f: impl FnOnce(&mut Self) -> Result<Arc<Tex>>) -> Result<Arc<Tex>> {
		let now = self.shelf.run;
		if let Some(k) = self.shelf.kept.get_mut(&key) {
			k.used = now;
			return Ok(k.tex.clone());
		}
		let t = f(self)?;
		self.shelf.kept.insert(key, Kept { tex: t.clone(), used: now });
		Ok(t)
	}
	fn key(&self, op: usize, out: &str) -> u64 {
		let mut h = FxHasher::default();
		(self.ops[op].key, out).hash(&mut h);
		h.finish()
	}
	/// Publish an output of a node with passes of its own.
	pub fn set(&mut self, op: usize, out: &str, t: Arc<Tex>) {
		let k = self.key(op, out);
		let used = self.shelf.run;
		self.shelf.kept.insert(k, Kept { tex: t, used });
	}
	pub fn picture(&mut self, op: usize, out: &str) -> Result<Arc<Tex>> {
		let k = self.key(op, out);
		let now = self.shelf.run;
		if let Some(x) = self.shelf.kept.get_mut(&k) {
			x.used = now;
			return Ok(x.tex.clone());
		}
		let o = &self.ops[op];
		if let Some(w) = kinds::work(o.kind()) {
			w(self, op).with_context(|| self.ops[op].name.clone())?;
			let r = self.shelf.kept.get(&k).map(|x| x.tex.clone()).ok_or_else(|| anyhow!("'{}' has no output '{out}'", self.ops[op].name));
			self.release(op);
			return r;
		}
		let t = self.canvas(match o.output(out) {
			K::Float | K::Int | K::Bool => Fmt::Num,
			K::Color => Fmt::Color,
			_ => Fmt::Full,
		})?;
		self.kernel(op, out, &t)?;
		self.set(op, out, t.clone());
		Ok(t)
	}
	/// Finished frames are large: what nobody needs any more goes at once.
	fn release(&mut self, op: usize) {
		if self.i.keep {
			return;
		}
		for v in self.ops[op].ins.values() {
			if let In::From(i, _) = v {
				let i = *i;
				self.users[i] = self.users[i].saturating_sub(1);
				if self.users[i] == 0 {
					for o in &self.ops[i].socks.outputs {
						let k = self.key(i, &o.name);
						self.shelf.kept.remove(&k);
					}
				}
			}
		}
	}
	/// The small tree of everything that is written into one kernel, and the pictures it reads.
	fn gather(&mut self, op: usize, only_values: bool) -> Result<(NodeTree, Vec<Arc<Tex>>)> {
		let mut t = NodeTree::new(TreeKind::Compositor);
		let mut tex: Vec<Arc<Tex>> = Vec::new();
		let mut todo = vec![op];
		let mut seen = rustc_hash::FxHashSet::default();
		while let Some(i) = todo.pop() {
			if !seen.insert(i) {
				continue;
			}
			let o = &self.ops[i];
			let far = kinds::far(o.kind());
			let mut n = Node { id: i as u32 + 1, name: o.node.name.clone(), kind: o.node.kind.clone(), params: o.node.params.clone(), ..Default::default() };
			for (s, v) in &o.ins {
				let is_far = !only_values && far.contains(&s.as_str());
				let (p, kind) = match v {
					_ if is_far => (self.pic(i, s)?, o.socket(s)),
					In::Nothing => continue,
					In::Value(v) => {
						n.inputs.insert(s.clone(), v.clone());
						continue;
					}
					// worked out in the same kernel
					In::From(j, out) if only_values || self.ops[*j].uniform || !self.root[*j] => {
						todo.push(*j);
						t.links.push(Link { from: *j as u32 + 1, from_socket: out.clone(), to: n.id, to_socket: s.clone() });
						continue;
					}
					In::From(j, out) => (self.picture(*j, out)?, self.ops[*j].output(out)),
				};
				let slot = match tex.iter().position(|x| Arc::ptr_eq(x, &p)) {
					Some(k) => k,
					None => {
						tex.push(p);
						tex.len() - 1
					}
				};
				let k = match kind {
					K::Float | K::Int | K::Bool => 0,
					K::Color => 1,
					_ => 2,
				};
				let id = TEXTURES + slot as u32 * 4 + k as u32;
				if t.node(id).is_none() {
					let name = SLOT_KINDS[k].0;
					t.nodes.push(Node { id, name: name.into(), kind: name.into(), params: [("slot".to_string(), Value::Int(slot as i64)), ("one".to_string(), Value::Bool(tex[slot].w == 1 && tex[slot].h == 1))].into_iter().collect(), ..Default::default() });
				}
				t.links.push(Link { from: id, from_socket: "Out".into(), to: n.id, to_socket: s.clone() });
			}
			t.nodes.push(n);
		}
		if tex.len() > SLOTS {
			bail!("too many pictures meet in one place");
		}
		Ok((t, tex))
	}
	/// Write one output of a pixel by pixel node, with everything that hangs on it, into `out`.
	fn kernel(&mut self, op: usize, socket: &str, out: &Arc<Tex>) -> Result<()> {
		let (tree, tex) = self.gather(op, false)?;
		let p = shader::compile_pixel(self.i.doc, &tree, Options::default(), op as u32 + 1, socket)?;
		let shape = Shape { tex: tex.len(), buf: 0, out: [Some(out.format()), None] };
		let mut h = FxHasher::default();
		(2u8, &p.code, shape).hash(&mut h);
		let libs = p.libs.clone();
		let code = &p.code;
		let pipe = self.card.pipe(&self.ops[op].name, h.finish(), shape, || {
			let lib = shader::library(libs.into_iter().chain(["mixh".to_string(), "c_tap".to_string()]))?;
			Ok(format!("{COMMON}\n{SHADE}\n{lib}\n{}", code.replace("@@", "0")))
		})?;
		let mut nums = self.head.to_vec();
		(nums[0], nums[1]) = (self.i.size.0 as f32, self.i.size.1 as f32);
		nums.extend(&p.params);
		let src: Vec<&Tex> = tex.iter().map(|t| &**t).collect();
		self.dispatch(&self.ops[op].name.clone(), &pipe, &nums, &src, &[], &[out], None)?;
		// everything in this kernel has had its use of the pictures
		if !self.i.keep {
			let ids: Vec<usize> = tree.nodes.iter().filter(|n| n.id < TEXTURES).map(|n| n.id as usize - 1).collect();
			for i in ids {
				self.release(i);
			}
		}
		Ok(())
	}
	pub(crate) fn finish(mut self) -> Result<Vec<Note>> {
		self.flush()?;
		Ok(std::mem::take(&mut self.notes))
	}
}
pub(crate) const COMMON: &str = include_str!("common.wgsl");
const SHADE: &str = include_str!("shade.wgsl");
pub(crate) const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

/// Which operations get a picture of their own, and how many want each.
fn plan(ops: &[Op], sinks: &[usize], apart: bool) -> (Vec<bool>, Vec<u32>) {
	let mut root = vec![apart; ops.len()];
	let mut users = vec![0u32; ops.len()];
	let mut need = vec![false; ops.len()];
	// the kernel an operation is written into
	let mut home: Vec<Option<usize>> = vec![None; ops.len()];
	for s in sinks {
		root[*s] = true;
		need[*s] = true;
		users[*s] += 1;
	}
	for i in (0..ops.len()).rev() {
		if !need[i] {
			continue;
		}
		let work = kinds::is_work(ops[i].kind());
		root[i] |= work;
		let me = if root[i] { i } else { home[i].unwrap_or(i) };
		let far = kinds::far(ops[i].kind());
		for (s, v) in &ops[i].ins {
			let In::From(j, _) = v else { continue };
			need[*j] = true;
			users[*j] += 1;
			let j = *j;
			// single values are cheap enough to be worked out wherever they are used
			if ops[j].uniform {
				continue;
			}
			if work || far.contains(&s.as_str()) || home[j].is_some_and(|h| h != me) {
				root[j] = true;
			}
			home[j].get_or_insert(me);
		}
	}
	// an operation below one that became a root later belongs to that root: once more with what is known now
	loop {
		let mut again = false;
		home.fill(None);
		for i in (0..ops.len()).rev() {
			if !need[i] {
				continue;
			}
			let me = if root[i] { i } else { home[i].unwrap_or(i) };
			for v in ops[i].ins.values() {
				let In::From(j, _) = v else { continue };
				if ops[*j].uniform {
					continue;
				}
				match home[*j] {
					Some(h) if h != me && !root[*j] => {
						root[*j] = true;
						again = true;
					}
					Some(_) => {}
					None => home[*j] = Some(me),
				}
			}
		}
		if !again {
			break;
		}
	}
	(root, users)
}

/// A setting as four numbers, read as what the socket carries.
pub(crate) fn four(v: &Value, k: K) -> [f32; 4] {
	match k {
		K::Float | K::Int => [v.f32(), 0.0, 0.0, 1.0],
		K::Bool => [v.as_bool().unwrap_or(v.f32() > 0.0) as u32 as f32, 0.0, 0.0, 1.0],
		K::Color => match v {
			Value::Vec4(c) => c.to_array(),
			Value::List(l) if l.len() > 3 => v.vec4().to_array(),
			_ => v.vec3().extend(1.0).to_array(),
		},
		_ => v.vec4().to_array(),
	}
}
fn convert(v: [f32; 4], from: K, to: K) -> [f32; 4] {
	let single = |k| matches!(k, K::Float | K::Int | K::Bool);
	match (single(from), single(to)) {
		(true, false) => [v[0], v[0], v[0], 1.0],
		(false, true) => [if from == K::Color { Vec3::new(v[0], v[1], v[2]).dot(LUMA) } else { (v[0] + v[1] + v[2]) / 3.0 }, 0.0, 0.0, 1.0],
		_ => v,
	}
}

const SLOT_KINDS: [(&str, K); 3] = [("comp_num", K::Float), ("comp_color", K::Color), ("comp_vector", K::Vector)];
/// The nodes that stand for pictures inside a kernel.
pub(super) fn register_slots() {
	use r3d_core::defs::{Def, PropDef, SocketDef};
	for (id, kind) in SLOT_KINDS {
		let d = Def::new(id, "Picture", "internal").props([PropDef::new("slot", 0i64), PropDef::new("one", false)]).outputs([SocketDef::plain("Out", kind)]).trees(&[TreeKind::Texture]);
		shader::register(d, |c, n| {
			let s = c.param(n, "slot").as_i64().unwrap_or(0);
			let e = if c.pb(n, "one") { format!("textureLoad(t{s}, vec2i(0), 0)") } else { format!("textureLoad(t{s}, vec2i((*{}).P.xy), 0)", c.sh) };
			match n.kind.as_str() {
				"comp_num" => c.out(n, "Out", Ty::Float, &format!("{e}.x")),
				"comp_color" => c.out(n, "Out", Ty::Rgba, &e),
				_ => c.out(n, "Out", Ty::Vec, &format!("{e}.xyz")),
			}
			Ok(())
		});
	}
}
/// Name of the picture behind a socket that is looked at anywhere.
pub fn far(c: &Ctx, n: &Node, socket: &str) -> Result<String> {
	let s = c.source(n, socket).ok_or_else(|| anyhow!("'{socket}' needs a picture"))?;
	Ok(format!("t{}", c.param(s, "slot").as_i64().unwrap_or(0)))
}
pub(crate) fn hash_all(v: &impl std::fmt::Debug) -> u64 {
	let mut h = FxHasher::default();
	hash_of(v, &mut h);
	h.finish()
}
