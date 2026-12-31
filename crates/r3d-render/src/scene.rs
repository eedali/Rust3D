//! From the evaluated document to the graphics card: meshes, groups that move as one, materials, lights, the world.
use crate::skin::{Skinner, Task, looks};
use crate::heap::{Block, Heap};
use crate::kernel::{Defines, KernelCache, Programs, Role};
use crate::soft::{self, Soft};
use crate::tracer::Globals;
use crate::tables;
use anyhow::{Result, bail};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};
use parking_lot::Mutex;
use r3d_core::random::{jenkins, unit};
use r3d_core::{Buf, DataKind, Document, Grid, Id, Image, LightKind, Material, Object, Pixels, World as WorldData, WorldKind};
use r3d_eval::{EvalScene, Evaluator, Instance, Moment, Options};
use r3d_geom::tri::Normals;
use r3d_geom::{TriMesh, edges};
use r3d_gpu::wgpu::util::DeviceExt;
use r3d_gpu::wgpu::{self, *};
use r3d_gpu::{Gpu, MAX_TEXTURES, storage_ro, storage_rw, uniform_at};
use r3d_nodes::shader::{self, Program, uses};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;
use std::sync::Arc;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct InstRec {
	pub tex: [[f32; 4]; 4],
	pub local: [[f32; 4]; 4],
	pub color: [f32; 4],
	pub opacity: f32,
	pub random: f32,
	pub pass_id: u32,
	pub flags: u32,
	pub mesh: u32,
	pub mats: u32,
	pub object: u32,
	pub light: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq, Default)]
pub struct LightRec {
	pub pos: [f32; 3],
	pub kind: u32,
	pub u: [f32; 3],
	pub a: f32,
	pub v: [f32; 3],
	pub b: f32,
	pub n: [f32; 3],
	pub area: f32,
	pub color: [f32; 3],
	pub pick: f32,
	pub diffuse: f32,
	pub specular: f32,
	pub volume: f32,
	pub flags: u32,
	pub hu: [f32; 3],
	pub cdf: f32,
	pub hv: [f32; 3],
	pub radius: f32,
}
/// The world as the kernel sees it.
#[derive(Clone, Debug, Default)]
pub struct WorldRec {
	pub studio: bool,
	pub backdrop: bool,
	pub top: Vec3,
	pub side: Vec3,
	pub low: Vec3,
	pub back: Vec3,
	pub tilt: f32,
	pub halo: f32,
	/// colour, or strength of the picture
	pub env: Vec3,
	pub turn: f32,
	pub env_tex: Option<u32>,
	pub env_cdf: u32,
	pub env_w: u32,
	pub env_h: u32,
	pub env_pick: f32,
	/// parameters of its nodes
	pub nodes: Option<u32>,
	pub fog: Vec3,
	pub fog_g: f32,
}

/// Where rays look for triangles: a structure of the hardware, or a tree of our own on cards without it.
#[derive(Clone)]
pub enum Below {
	Hard(Blas),
	Soft(Soft),
}
impl Below {
	fn release(&self, heap: &mut Heap) {
		if let Below::Soft(s) = self {
			heap.release(s.block);
		}
	}
}
pub struct Group {
	/// one per time slice; more than one only for meshes that bend while the shutter is open
	pub blas: Vec<Below>,
	pub first: u32,
	pub mask: u8,
	/// transform at every moment, or one for all
	pub motion: Vec<Mat4>,
}
pub struct Stage {
	pub insts: Vec<InstRec>,
	pub groups: Vec<Group>,
	pub lights: Vec<LightRec>,
	/// openings that let the light of the world in
	pub windows: Vec<LightRec>,
	/// lights that shine only where a ray leaves the scene; they come first in `lights`
	pub cards: u32,
	pub world: WorldRec,
	pub programs: Programs,
	pub nee: bool,
	pub emitters: u32,
	pub emitter_count: u32,
	pub emit_pick: f32,
	pub slices: u32,
	/// something other than even fog fills a part of the scene
	pub volumes: bool,
	/// some smoke is blurred by its speed
	pub flow: bool,
	/// some things show only their shadows; some are holes
	pub catcher: bool,
	pub holdout: bool,
	/// lists in the heap: volumes round the lens; the volume of the whole world; programs of the lights
	pub vol_start: u32,
	pub vol_world: u32,
	pub light_nodes: u32,
	/// how far fog of the world goes on along a ray
	pub reach: f32,
	pub errors: Vec<String>,
	pub triangles: usize,
	/// which instance of the evaluated scene every record is
	pub things: Vec<u32>,
}

struct MeshBlock {
	block: Block,
	/// absolute offsets of: index, position, normal, uv, material, edges, attributes
	at: [u32; 7],
	used: u64,
	kept: Kept,
}
/// What a mesh may have in common with the next version of it, which is then written over it.
struct Kept {
	shaded: bool,
	/// normals per vertex
	normals: Option<Buf<u32>>,
	uvs: Option<Buf<[Vec2; 3]>>,
	slots: Buf<u32>,
	attrs: Vec<String>,
}
struct Bottom {
	blas: Vec<Below>,
	/// members with the place they had when it was built
	local: Vec<Mat4>,
	used: u64,
}
#[derive(PartialEq, Eq, Hash, Clone)]
struct BottomKey(Vec<(u64, u32)>);

/// Everything on the graphics card that outlives a frame.
pub struct Store {
	pub heap: Heap,
	/// what every kernel that looks at the scene gets: the scene, and its pictures
	pub layouts: [BindGroupLayout; 2],
	/// grids of volumes by their data, whose address nobody else gets while it is a key here
	grids: FxHashMap<(usize, [u32; 16]), (Block, u64, std::sync::Weak<Vec<f32>>)>,
	/// parameters of the world's nodes, and what they were made from
	world: Option<Sky>,
	meshes: FxHashMap<(u64, u64), MeshBlock>,
	/// the last mesh of every topology, by what the materials need of it
	latest: FxHashMap<(u64, u64), u64>,
	bottoms: FxHashMap<BottomKey, Bottom>,
	bends: FxHashMap<(Id<Object>, u64), Bend>,
	/// moves meshes that hang on bones, and what it has to do before the structures are built
	skinner: Skinner,
	tasks: Vec<Task>,
	pub textures: Textures,
	params: Block,
	last_params: Vec<u32>,
	pub lut: u32,
	pub filters: FxHashMap<u8, u32>,
	env: FxHashMap<(usize, u32), (Block, u32, u32, Vec3)>,
	programs: Mutex<FxHashMap<([u64; 3], bool, bool, bool, Role), Option<Arc<Program>>>>,
	probes: Option<(u64, Arc<Vec<Moment>>)>,
	tick: u64,
	errors: Vec<String>,
}
struct Sky {
	code: String,
	params: Vec<u32>,
	block: Block,
	cdf: Block,
	size: (u32, u32),
	mean: Vec3,
}
struct Bend {
	block: Block,
	blas: Vec<Below>,
	verts: u32,
	tris: u32,
	used: u64,
}

pub struct Prepare<'a> {
	pub gpu: &'a Gpu,
	pub eval: &'a Evaluator,
	/// the document with its animation curves, for looking at other times
	pub doc: &'a Document,
	pub scene: &'a EvalScene,
	/// moments of the open shutter, or empty
	pub moments: &'a [Moment],
	/// how many samples share them
	pub samples: u32,
	pub options: Options,
	/// final picture: constants in the code, static parts merged
	pub final_quality: bool,
	pub slices: usize,
	/// where the lens is
	pub eye: Option<Vec3>,
	pub kernels: &'a KernelCache,
	/// light groups that are wanted as pictures of their own
	pub light_groups: &'a [String],
}
impl Prepare<'_> {
	/// Number of a light group as it stands in the flags of lamps and things.
	fn group(&self, name: &str) -> u32 {
		if name.is_empty() { 0 } else { self.light_groups.iter().position(|g| g == name).map_or(0, |i| i as u32 + 1) }
	}
}

impl Store {
	pub fn new(gpu: &Gpu) -> Result<Store> {
		let cs = ShaderStages::COMPUTE;
		let scene = gpu.layout("scene", cs, &[uniform_at(false), uniform_at(true), storage_ro(), storage_ro(), storage_ro()]);
		let sampler = |b| BindGroupLayoutEntry { binding: b, visibility: cs, ty: BindingType::Sampler(SamplerBindingType::Filtering), count: None };
		let pictures = gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor {
			label: Some("pictures"),
			entries: &[
				sampler(0),
				sampler(1),
				BindGroupLayoutEntry { binding: 2, visibility: cs, ty: BindingType::Texture { sample_type: TextureSampleType::Float { filterable: true }, view_dimension: TextureViewDimension::D2, multisampled: false }, count: NonZeroU32::new(r3d_gpu::MAX_TEXTURES) },
			],
		});
		let mut heap = Heap::new(gpu, 6 << 20);
		let lut: Vec<u32> = tables::LOBES.iter().chain(&*tables::RISE).chain(&*tables::MEANS).map(|f| f.to_bits()).chain(tables::FIBRES.as_chunks().0.iter().map(|b| u32::from_le_bytes(*b))).collect();
		let b = heap.alloc(gpu, lut.len() as u32)?;
		heap.write(gpu, b.at, &lut);
		Ok(Store {
			layouts: [scene, pictures],
			grids: Default::default(),
			world: None,
			heap,
			meshes: Default::default(),
			latest: Default::default(),
			bottoms: Default::default(),
			bends: Default::default(),
			skinner: Skinner::new(gpu)?,
			tasks: Vec::new(),
			textures: Textures::new(gpu),
			params: Block::default(),
			last_params: Vec::new(),
			lut: b.at,
			filters: Default::default(),
			env: Default::default(),
			programs: Default::default(),
			probes: None,
			tick: 0,
			errors: Vec::new(),
		})
	}
	pub fn filter(&mut self, gpu: &Gpu, k: r3d_core::PixelFilter) -> Result<u32> {
		if let Some(f) = self.filters.get(&(k as u8)) {
			return Ok(*f);
		}
		let t: Vec<u32> = tables::filter(k).iter().map(|f| f.to_bits()).collect();
		let b = self.heap.alloc(gpu, t.len() as u32)?;
		self.heap.write(gpu, b.at, &t);
		self.filters.insert(k as u8, b.at);
		Ok(b.at)
	}

	/// Bring the scene of one frame onto the card. Only what changed since the last call is built and sent.
	pub fn prepare(&mut self, p: &Prepare) -> Result<Stage> {
		self.tick += 1;
		self.errors.clear();
		self.tasks.clear();
		let (doc, gpu) = (&p.scene.doc, p.gpu);
		// smoke that is blurred by its own speed reaches out of its box
		let fps = doc.active_scene().fps as f32;
		let span = p.moments.first().zip(p.moments.last()).map(|(a, b)| (a.time - p.options.time).abs().max((b.time - p.options.time).abs()) as f32);
		let flows: Vec<Option<(Grid, f32)>> = p.scene.instances.iter().map(|i| i.volume.as_ref().filter(|_| span.is_some()).and_then(|v| v.flow(fps))).collect();
		let wide: Vec<Option<Instance>> = p.scene.instances.iter().zip(&flows).map(|(i, f)| f.as_ref().map(|(g, k)| reach(i, g, k * span.unwrap_or(0.0)))).collect();
		let kept: Vec<u32> = (0..p.scene.instances.len() as u32).filter(|i| p.scene.instances[*i as usize].mesh.indices.len() < (1 << 28)).collect();
		let list: Vec<&Instance> = kept.iter().map(|i| wide[*i as usize].as_ref().unwrap_or(&p.scene.instances[*i as usize])).collect();

		// ---- materials
		let mut animated: FxHashSet<Id<Material>> = p.eval.plan(p.doc).touched().filter_map(|r| r.id::<Material>()).collect();
		// the time is written into the program
		let timed = |t: &r3d_core::NodeTree| t.nodes.iter().any(|n| n.kind == "scene_time" || (n.kind == "attribute" && n.params.get("type").and_then(|v| v.as_str()) == Some("view_layer")));
		animated.extend(doc.materials.iter().filter(|(_, m)| timed(&m.nodes)).map(|m| m.0));
		let groups_move = p.eval.plan(p.doc).touched().any(|r| r.kind == DataKind::NodeGroup) || doc.node_groups.iter().any(|(_, t)| timed(&t.nodes));
		let mut wanted: Vec<Option<Id<Material>>> = Vec::new();
		let mut seen = FxHashMap::default();
		for i in &list {
			for m in &i.materials {
				seen.entry(*m).or_insert_with(|| {
					wanted.push(*m);
					wanted.len() - 1
				});
			}
		}
		let compiled: Vec<Arc<Program>> = wanted.par_iter().map(|m| self.program(doc, *m, p.final_quality, m.is_some_and(|m| animated.contains(&m)) || groups_move, Role::Surface).unwrap()).collect();
		let inside: Vec<Option<Arc<Program>>> = wanted.par_iter().map(|m| self.program(doc, *m, p.final_quality, m.is_some_and(|m| animated.contains(&m)) || groups_move, Role::Volume)).collect();
		let mut programs = Programs::default();
		let mut params: Vec<u32> = vec![0; 6];
		let mut records: Vec<(u32, u32)> = Vec::new();
		for (c, id) in compiled.iter().zip(&wanted) {
			for e in &c.errors {
				let n = id.and_then(|i| doc.materials.get(i)).map(|m| m.name.as_str()).unwrap_or("default");
				self.errors.push(format!("material '{n}': {e}"));
			}
			// the word before the parameters says whose they are
			params.push(id.map_or(u32::MAX, |i| i.idx));
			let at = params.len() as u32;
			params.extend(c.params.iter().map(|f| f.to_bits()));
			for (slot, img) in &c.images {
				params[at as usize + slot] = self.textures.get(gpu, doc, *img)?;
			}
			records.push((programs.add(Role::Surface, c), at));
		}
		// the insides of closed meshes, and smoke: the box round it is not there at all
		let mut fills: Vec<Option<(u32, u32, bool)>> = Vec::new();
		for (c, id) in inside.iter().zip(&wanted) {
			fills.push(c.as_ref().map(|c| self.fill(gpu, doc, c, *id, &mut programs, &mut params)).transpose()?);
		}
		let mut smoke = None;
		if list.iter().any(|i| i.volume.is_some()) {
			let clear = programs.add(Role::Surface, &Program { code: "fn mat_@@(s: ptr<function, Sh>, m: u32) -> Surf { var r = surf_new((*s).N); r.alpha = 0.; return r; }\n".into(), uses: uses::ALPHA, ..Default::default() });
			let c = SMOKE.with_borrow_mut(|c| c.get_or_insert_with(plain_smoke).clone());
			smoke = Some((clear, self.fill(gpu, doc, &c, None, &mut programs, &mut params)?));
		}

		// ---- meshes: which of them bend while the shutter is open
		let (first, last) = (p.moments.first(), p.moments.last());
		let mut bend: Vec<bool> = list
			.par_iter()
			.map(|i| match (first, last) {
				(Some(a), Some(b)) if (i.copy == 0 && deformable(doc, i.object)) || p.eval.flies(i) => {
					let m = |m: &Moment| p.eval.mesh_in_motion(i, m, &p.options);
					match (m(a), m(b)) {
						(Some(a), Some(b)) => !Arc::ptr_eq(&a, &b) && a.topology == b.topology,
						_ => false,
					}
				}
				_ => false,
			})
			.collect();
		// what rays sent from shaders want to know of whatever they meet
		let far: BTreeSet<&String> = compiled.iter().chain(inside.iter().flatten()).flat_map(|c| &c.far).collect();
		let need: Vec<(u64, Vec<f32>, Vec<String>, bool)> = list
			.iter()
			.zip(&mut bend)
			.map(|(i, bend)| {
				let radius: Vec<f32> = i.materials.iter().map(|m| compiled[seen[m]].edge_radius).collect();
				let mut names: Vec<String> = i.materials.iter().flat_map(|m| compiled[seen[m]].attrs.iter().cloned()).chain(far.iter().map(|n| n.to_string())).collect();
				names.sort();
				names.dedup();
				let mut h = rustc_hash::FxHasher::default();
				if radius.iter().any(|r| *r > 0.0) {
					radius.iter().for_each(|r| r.to_bits().hash(&mut h));
				}
				names.hash(&mut h);
				radius.len().hash(&mut h);
				// a mesh on bones is one that bends, open shutter or not: the card puts it right. Rounded edges are kept with
				// the surface, though, and copies share what one of them needs
				let own = i.copy == 0 && gpu.ray && radius.iter().all(|r| *r <= 0.0) && Skinner::takes(gpu, &i.mesh);
				*bend |= own;
				own.hash(&mut h);
				(h.finish(), radius, names, own)
			})
			.collect();
		let mut todo: Vec<(u64, u64, usize)> = Vec::new();
		// what bends takes the memory of its last frame: a million particles would fill the card within seconds
		let mut before: FxHashMap<u64, u64> = FxHashMap::default();
		for (k, i) in list.iter().enumerate() {
			let key = (if bend[k] { i.mesh.topology } else { i.mesh.key }, need[k].0);
			match self.meshes.get_mut(&key) {
				Some(b) => b.used = self.tick,
				None if !todo.iter().any(|t| (t.0, t.1) == key) => todo.push((key.0, key.1, k)),
				_ => {}
			}
		}
		todo.retain(|&(key, needs, k)| {
			let i = list[k];
			if bend[k] {
				return true;
			}
			let old = self.latest.insert((i.mesh.topology, needs), key);
			let Some(old) = old.filter(|o| self.meshes.get(&(*o, needs)).is_some_and(|b| b.used < self.tick && b.kept.fits(&i.mesh, &need[k].2) && b.at[5] == 0)) else { return true };
			let mut b = self.meshes.remove(&(old, needs)).unwrap();
			b.kept.renew(gpu, &self.heap, &i.mesh, b.at, i.materials.len());
			b.used = self.tick;
			self.meshes.insert((key, needs), b);
			before.insert(key, old);
			false
		});
		let made: Vec<(Vec<u32>, [u32; 7])> = todo.par_iter().map(|t| pack_mesh(&list[t.2].mesh, &need[t.2].1, &need[t.2].2, need[t.2].3)).collect();
		for (t, (words, at)) in todo.iter().zip(made) {
			let b = self.alloc(gpu, words.len() as u32)?;
			let base = b.at;
			let mut words = words;
			// offsets inside the block become absolute
			let at = at.map(|a| if a == u32::MAX { 0 } else { a + base });
			relocate(&mut words, base, at);
			self.heap.write(gpu, base, &words);
			self.meshes.insert((t.0, t.1), MeshBlock { block: b, at, used: self.tick, kept: Kept::new(&list[t.2].mesh, &need[t.2].2) });
		}

		// ---- what moves together
		let probes = self.probes(p);
		let (sets, motion) = groups(&list, &bend, &ways(&list, p), p, &probes, doc);
		let mut stage = Stage {
			insts: Vec::with_capacity(list.len()),
			groups: Vec::with_capacity(sets.len()),
			lights: Vec::new(),
			windows: Vec::new(),
			cards: 0,
			world: WorldRec::default(),
			programs,
			nee: false,
			emitters: 0,
			emitter_count: 0,
			emit_pick: 0.0,
			slices: 1,
			volumes: false,
			flow: false,
			catcher: false,
			holdout: false,
			vol_start: 0,
			vol_world: 0,
			light_nodes: 0,
			reach: 1.0,
			errors: Vec::new(),
			triangles: 0,
			things: Vec::with_capacity(list.len()),
		};
		let mut build: Vec<(usize, Vec<BlasTriangleGeometrySizeDescriptor>, Vec<(u32, u32)>, Option<usize>)> = Vec::new();
		let mut transforms: Vec<[f32; 12]> = Vec::new();
		let mut fresh: Vec<Blas> = Vec::new();
		// which drawn thing every record belongs to, and the words that will point into the parameter block
		let mut order: Vec<usize> = Vec::with_capacity(list.len());
		let mut fix: Vec<usize> = Vec::new();
		let mut starts: Vec<(u32, u32, Mat4)> = Vec::new();
		let slices = p.slices.clamp(1, p.moments.len().max(1));
		for (set, motion) in sets.iter().zip(motion) {
			let base = stage.insts.len() as u32;
			let lead = list[set.members[0].0];
			let mut key = Vec::with_capacity(set.members.len());
			for &(k, local) in &set.members {
				let i = list[k];
				let mb = &self.meshes[&(if bend[k] { i.mesh.topology } else { i.mesh.key }, need[k].0)];
				let o = doc.objects.get(i.object).unwrap();
				// header of the mesh, then the materials of its slots
				let head = params.len() as u32;
				let mut h = [mb.at[0], mb.at[1], mb.at[2], mb.at[3], mb.at[4], 0, mb.at[5], mb.at[6], 0, 0, i.mesh.indices.len() as u32, 0];
				if i.materials.len() < 2 {
					h[4] = 0;
				}
				params.extend(h);
				// the box of the mesh as it was modelled
				let (lo, hi) = o.data_id::<r3d_core::Mesh>().and_then(|m| doc.meshes.get(m)).filter(|_| i.volume.is_none()).filter(|m| !m.positions.same(&i.mesh.src.positions)).and_then(|m| m.bounds()).unwrap_or(i.mesh.bounds);
				// a flat thing is in the middle
				let flat = (hi - lo).to_array().map(|d| d <= 1e-9);
				let size = [0, 1, 2].map(|k| if flat[k] { 1.0 } else { 1.0 / (hi - lo)[k] });
				let lo = lo - Vec3::from_array(flat.map(|f| if f { 0.5 } else { 0.0 }));
				params.extend(lo.to_array().into_iter().chain(size).map(f32::to_bits));
				let own: BTreeSet<&String> = i.materials.iter().flat_map(|m| [Some(&compiled[seen[m]]), inside[seen[m]].as_ref()]).flatten().flat_map(|c| &c.own).collect();
				let own: Vec<(u32, [f32; 4])> = own.into_iter().filter_map(|n| Some((shader::attr_key(n), carried(doc, i, n)?))).collect();
				if !own.is_empty() {
					fix.push(head as usize + 5);
					params[head as usize + 5] = params.len() as u32;
					params.push(own.len() as u32);
					own.iter().for_each(|(k, v)| {
						params.push(*k);
						params.extend(v.map(f32::to_bits));
					});
				}
				let mats = params.len() as u32;
				for m in &i.materials {
					let (a, b) = records[seen[m]];
					fix.push(params.len() + 1);
					params.extend(if i.volume.is_some() { [smoke.unwrap().0, 0] } else { [a, b] });
				}
				let fill = i.materials.iter().find_map(|m| fills[seen[m]]).or(i.volume.as_ref().map(|_| smoke.unwrap().1));
				if let Some((program, at, even)) = fill {
					stage.volumes = true;
					// the header points at the block: program, parameters, step, whether it is the same everywhere, grids
					fix.push(head as usize + 11);
					params[head as usize + 11] = params.len() as u32;
					fix.push(params.len() + 1);
					let size = Vec3::new(i.matrix.x_axis.truncate().length(), i.matrix.y_axis.truncate().length(), i.matrix.z_axis.truncate().length());
					let mut step = ((i.mesh.bounds.1 - i.mesh.bounds.0) * size).length() / 48.0;
					let mut grids = Vec::new();
					if let Some(v) = &i.volume {
						for (n, g) in v.grids.iter().filter(|g| g.1.dims.min_element() > 0) {
							grids.extend([shader::attr_key(n), self.grid(gpu, g)?]);
							let c = [g.transform.x_axis, g.transform.y_axis, g.transform.z_axis].map(|a| (a.truncate() * size).length());
							step = step.min(c[0].min(c[1]).min(c[2]));
						}
						if v.step_size > 0.0 {
							step = v.step_size;
						}
						if let Some((g, by)) = &flows[kept[k] as usize] {
							stage.flow = true;
							grids.extend([shader::attr_key(".flow"), self.grid(gpu, g)?, 0, by.to_bits()]);
						}
					}
					params.extend([program, at, step.max(1e-7).to_bits(), (even && i.volume.is_none()) as u32, grids.len() as u32 / 2]);
					params.extend(grids);
					if let Some(e) = p.eye.filter(|e| within(&i.mesh, i.matrix.inverse().transform_point3(*e))) {
						let _ = e;
						starts.push((stage.insts.len() as u32, params[head as usize + 11], i.matrix.inverse()));
					}
				}
				let mat = |m: Mat4| m.to_cols_array_2d();
				stage.insts.push(InstRec {
					tex: mat(o.texture_space),
					local: mat(local),
					// copies have the colour of what placed them
					color: doc.objects.get(i.root).unwrap_or(o).color.to_array(),
					opacity: o.opacity,
					random: i.random,
					pass_id: o.pass_index as u32,
					flags: (i.materials.iter().any(|m| compiled[seen[m]].uses & uses::GLASS != 0) as u32) << 3 | (o.shadow_catcher as u32) << 1 | (o.holdout as u32) << 2 | p.group(&o.light_group) << 8,
					mesh: head,
					mats,
					object: i.object.idx,
					light: 0.0,
				});
				stage.catcher |= o.shadow_catcher;
				stage.holdout |= o.holdout;
				order.push(k);
				stage.things.push(kept[k]);
				stage.triangles += i.mesh.indices.len();
				key.push((i.mesh.key, (i.object.idx).wrapping_mul(31).wrapping_add(i.copy as u32)));
			}
			let blas = if set.bends {
				stage.slices = slices as u32;
				let (k, local) = set.members[0];
				debug_assert!(local == Mat4::IDENTITY);
				let idx = self.meshes[&(list[k].mesh.topology, need[k].0)].at[0];
				let b = self.bend(p, list[k], slices, idx, &mut build, &mut fresh)?;
				let h = stage.insts[base as usize].mesh as usize;
				let stride = b.1 * 3;
				params[h + 1] = b.0;
				params[h + 8] = stride;
				if looks(&list[k].mesh).0 {
					params[h + 2] = b.0 + stride * slices as u32;
					params[h + 9] = b.2 * 3;
				}
				b.3
			} else {
				let locals: Vec<Mat4> = set.members.iter().map(|m| m.1).collect();
				// one mesh without a place of its own can be shared by all its copies
				let single = set.members.len() == 1 && locals[0] == Mat4::IDENTITY;
				let key = BottomKey(if single { vec![(lead.mesh.key, 0)] } else { key });
				let near = |a: &Mat4, b: &Mat4| a.abs_diff_eq(*b, 2e-6 * (1.0 + b.w_axis.abs().max_element()));
				match self.bottoms.get_mut(&key).filter(|b| b.local.iter().zip(&locals).all(|(a, b)| near(a, b))) {
					Some(b) => {
						b.used = self.tick;
						// shade with the very matrices the triangles were placed with
						for (i, l) in b.local.iter().enumerate() {
							stage.insts[base as usize + i].local = l.to_cols_array_2d();
						}
						b.blas.clone()
					}
					None if !gpu.ray => {
						let parts: Vec<soft::Part> = set.members.iter().map(|(k, m)| soft::Part { positions: &list[*k].mesh.positions, indices: &list[*k].mesh.indices, place: *m }).collect();
						let (w, t) = soft::triangles(&parts, None);
						let b = vec![Below::Soft(self.soft(gpu, &w, &t)?)];
						self.bottoms.insert(key, Bottom { blas: b.clone(), local: locals, used: self.tick });
						b
					}
					None => {
						let old = before.get(&lead.mesh.key).filter(|_| single).map(|o| BottomKey(vec![(*o, 0)]));
						let old = old.filter(|o| self.bottoms.get(o).is_some_and(|b| b.used < self.tick)).and_then(|o| self.bottoms.remove(&o));
						let mut sizes = Vec::new();
						let mut at = Vec::new();
						for &(k, _) in &set.members {
							let i = list[k];
							let mb = &self.meshes[&(i.mesh.key, need[k].0)];
							sizes.push(size_of_mesh(i.mesh.verts(), i.mesh.indices.len()));
							at.push((mb.at[1], mb.at[0]));
						}
						let tf = (!single).then_some(transforms.len());
						if !single {
							transforms.extend(locals.iter().map(|m| if gpu.info.backend == Backend::Metal { columns(*m) } else { rows(*m) }));
						}
						let mut flags = if lead.mesh.of.is_some() { AccelerationStructureFlags::PREFER_FAST_BUILD } else { AccelerationStructureFlags::PREFER_FAST_TRACE };
						if !single {
							flags |= AccelerationStructureFlags::USE_TRANSFORM;
						}
						let b = match old.and_then(|o| o.blas.into_iter().next()) {
							Some(Below::Hard(b)) => b,
							_ => gpu.checked("ray tracing structure", || {
								gpu.device.create_blas(&CreateBlasDescriptor { label: Some("blas"), flags, update_mode: AccelerationStructureUpdateMode::Build }, BlasGeometrySizeDescriptors::Triangles { descriptors: sizes.clone() })
							})?,
						};
						build.push((fresh.len(), sizes, at, tf));
						fresh.push(b.clone());
						let b = vec![Below::Hard(b)];
						self.bottoms.insert(key, Bottom { blas: b.clone(), local: locals, used: self.tick });
						b
					}
				}
			};
			stage.groups.push(Group { blas, first: base, mask: set.mask, motion });
		}

		// ---- light
		self.lights(p, &mut stage, &mut params, &mut fix, &list, &order, &compiled, &seen)?;
		if stage.volumes {
			if stage.flow {
				// the time of the first sample, from the frame on, and of every further one
				let (a, b, n) = (p.moments[0].time, p.moments[p.moments.len() - 1].time, p.moments.len());
				params.extend([(a - p.options.time) as f32, ((b - a) / (n - 1).max(1) as f64 * n as f64 / p.samples.max(1) as f64) as f32].map(f32::to_bits));
			}
			stage.vol_start = params.len() as u32;
			starts.truncate(4);
			params.push(starts.len() as u32);
			for (inst, block, m) in starts {
				fix.push(params.len() + 1);
				params.extend([inst, block]);
				params.extend([m.x_axis, m.y_axis, m.z_axis, m.w_axis].iter().flat_map(|c| c.truncate().to_array()).map(f32::to_bits));
			}
		}

		// ---- parameters: one block, rewritten only when something in it changed
		if self.params.words < params.len() as u32 {
			self.heap.release(self.params);
			self.params = self.alloc(gpu, params.len() as u32 * 5 / 4)?;
			self.last_params.clear();
		}
		let base = self.params.at;
		for i in &mut stage.insts {
			i.mesh += base;
			i.mats += base;
		}
		fix.iter().for_each(|f| params[*f] += base);
		if params != self.last_params {
			self.heap.write(gpu, base, &params);
			self.last_params = params;
		}
		for at in [&mut stage.emitters, &mut stage.vol_start, &mut stage.vol_world, &mut stage.light_nodes] {
			if *at != 0 {
				*at += base;
			}
		}

		self.skinner.run(gpu, &self.heap.buf, &std::mem::take(&mut self.tasks))?;

		// ---- build what is new
		if !build.is_empty() {
			let tf = (!transforms.is_empty()).then(|| gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("placement"), contents: bytemuck::cast_slice(&transforms), usage: BufferUsages::BLAS_INPUT }));
			let entries: Vec<BlasBuildEntry> = build
				.iter()
				.map(|(b, sizes, at, t)| BlasBuildEntry {
					blas: &fresh[*b],
					geometry: BlasGeometries::TriangleGeometries(
						sizes
							.iter()
							.zip(at)
							.enumerate()
							.map(|(i, (size, (pos, idx)))| BlasTriangleGeometry {
								size,
								vertex_buffer: &self.heap.buf,
								first_vertex: pos / 3,
								vertex_stride: 12,
								index_buffer: Some(&self.heap.buf),
								first_index: Some(*idx),
								transform_buffer: t.and(tf.as_ref()),
								transform_buffer_offset: t.map(|t| (t + i) as u64 * 48),
							})
							.collect(),
					),
				})
				.collect();
			gpu.checked("ray tracing structure", || {
				let mut e = gpu.encoder("build");
				e.build_acceleration_structures(entries.iter(), []);
				gpu.submit_structures(e)
			})??;
		}
		self.sweep();
		stage.errors = std::mem::take(&mut self.errors);
		stage.errors.extend(p.scene.errors.iter().map(|(o, e)| format!("{}: {e}", doc.objects.get(*o).map(|o| o.name.as_str()).unwrap_or("?"))));
		Ok(stage)
	}

	/// Memory for a block; throws out what has not been used lately when the card is full.
	pub(crate) fn alloc(&mut self, gpu: &Gpu, words: u32) -> Result<Block> {
		if self.heap.tight(words) {
			self.evict(2);
		}
		match self.heap.alloc(gpu, words) {
			Ok(b) => Ok(b),
			Err(_) => {
				self.evict(0);
				self.heap.alloc(gpu, words)
			}
		}
	}
	fn soft(&mut self, gpu: &Gpu, words: &[u32], t: &soft::Tree) -> Result<Soft> {
		let block = self.alloc(gpu, words.len() as u32)?;
		self.heap.write(gpu, block.at, words);
		Ok(Soft { block, lo: t.around.lo, hi: t.around.hi })
	}
	fn sweep(&mut self) {
		if self.tick.is_multiple_of(64) {
			self.evict(256);
		}
	}
	fn evict(&mut self, age: u64) {
		let old = self.tick.saturating_sub(age);
		let heap = &mut self.heap;
		self.meshes.retain(|_, m| m.used >= old || {
			heap.release(m.block);
			false
		});
		self.latest.retain(|k, m| self.meshes.contains_key(&(*m, k.1)));
		self.bends.retain(|_, b| b.used >= old || {
			b.blas.iter().for_each(|b| b.release(heap));
			heap.release(b.block);
			false
		});
		self.grids.retain(|_, b| b.1 >= old || {
			heap.release(b.0);
			false
		});
		self.bottoms.retain(|_, b| b.used >= old || {
			b.blas.iter().for_each(|b| b.release(heap));
			false
		});
	}

	/// Compiled nodes of a material. None: it has no volume.
	fn program(&self, doc: &Document, m: Option<Id<Material>>, inline: bool, animated: bool, role: Role) -> Option<Arc<Program>> {
		static EMPTY: std::sync::LazyLock<Material> = std::sync::LazyLock::new(Material::default);
		let mat = m.and_then(|m| doc.materials.get(m)).unwrap_or(&EMPTY);
		// the tree itself is the key; node groups can be anywhere inside, so their state counts for all
		let stamp = m.filter(|_| !animated).and_then(|m| doc.materials.slot(m)).map(|s| s.stamp);
		let key = ([stamp.unwrap_or(0), doc.node_groups.stamp(), doc.images.stamp()], inline, animated, m.is_none(), role);
		if (stamp.is_some() || m.is_none())
			&& let Some(p) = self.programs.lock().get(&key)
		{
			return p.clone();
		}
		let o = shader::Options { inline, blend: false };
		let p = if role == Role::Volume { shader::compile_volume(doc, &mat.nodes, o, animated) } else { Some(shader::compile(doc, &mat.nodes, o, animated)) }.map(Arc::new);
		if stamp.is_some() || m.is_none() {
			let mut c = self.programs.lock();
			if c.len() > 2048 {
				c.clear();
			}
			c.insert(key, p.clone());
		}
		p
	}
	/// Take a volume program in: its number, where its parameters are, and whether it is the same everywhere.
	fn fill(&mut self, gpu: &Gpu, doc: &Document, c: &Program, id: Option<Id<Material>>, programs: &mut Programs, params: &mut Vec<u32>) -> Result<(u32, u32, bool)> {
		for e in &c.errors {
			let n = id.and_then(|i| doc.materials.get(i)).map(|m| m.name.as_str()).unwrap_or("default");
			self.errors.push(format!("volume of material '{n}': {e}"));
		}
		let at = self.own(gpu, doc, c, params)?;
		Ok((programs.add(Role::Volume, c), at, even(&c.code)))
	}
	/// Parameters of a program among all others.
	fn own(&mut self, gpu: &Gpu, doc: &Document, c: &Program, params: &mut Vec<u32>) -> Result<u32> {
		let at = params.len();
		params.extend(c.params.iter().map(|f| f.to_bits()));
		for (slot, img) in &c.images {
			params[at + slot] = self.textures.get(gpu, doc, *img)?;
		}
		Ok(at as u32)
	}
	/// A grid on the card: size, channels, place to cell, then the values.
	fn grid(&mut self, gpu: &Gpu, g: &Grid) -> Result<u32> {
		let m = g.transform.inverse();
		let key = (g.data.key(), g.transform.to_cols_array().map(f32::to_bits));
		if let Some(b) = self.grids.get_mut(&key) {
			b.1 = self.tick;
			return Ok(b.0.at);
		}
		let c = if g.channels == 3 { 3 } else { 1 };
		let mut w = vec![g.dims.x, g.dims.y, g.dims.z, c];
		w.extend(rows(m).map(f32::to_bits));
		if c == g.channels {
			w.extend(g.data.iter().map(|v| v.to_bits()));
		} else {
			w.extend(g.data.chunks(g.channels.max(1) as usize).map(|v| v[0].to_bits()));
		}
		let b = self.alloc(gpu, w.len() as u32)?;
		self.heap.write(gpu, b.at, &w);
		self.grids.insert(key, (b, self.tick, g.data.claim()));
		Ok(b.at)
	}
	/// The world's nodes: parameters of their own, and a map of where they are bright. Made anew only when they change.
	fn world_nodes(&mut self, p: &Prepare, tree: &r3d_core::NodeTree, stage: &mut Stage, o: &mut WorldRec) -> Result<()> {
		let (doc, gpu) = (&p.scene.doc, p.gpu);
		let c = shader::compile_world(doc, tree, shader::Options { inline: false, blend: true }, true);
		self.errors.extend(c.errors.iter().map(|e| format!("world: {e}")));
		let mut params = Vec::new();
		self.own(gpu, doc, &c, &mut params)?;
		if !self.world.as_ref().is_some_and(|w| w.code == c.code && w.params == params) {
			if let Some(w) = self.world.take() {
				self.heap.release(w.block);
				self.heap.release(w.cdf);
			}
			let block = self.alloc(gpu, params.len().max(1) as u32)?;
			self.heap.write(gpu, block.at, &params);
			// as fine as the pictures and suns it holds
			let wide = c.images.iter().filter_map(|i| doc.images.get(i.1)).map(|i| i.width as u32).max().unwrap_or(0).max(if c.libs.iter().any(|l| l.starts_with("sky")) { 2048 } else { 1024 });
			let (w, h) = (wide.clamp(1024, 2048), wide.clamp(1024, 2048) / 2);
			let mut one = Programs::default();
			one.add(Role::World, &c);
			let mut d = Defines::default();
			one.defines(&mut d);
			d.set("SOFT", !gpu.ray).set("BATCH", 1u32).set("THROUGH", 0u32).set("FINE", wide.div_ceil(w).min(4)).set("TEXTURES", if c.uses & uses::IMAGES != 0 { self.textures.len().max(1) } else { 0 });
			let src = one.source(&d, &[include_str!("bake.wgsl")])?;
			let layout = gpu.layout("sky", ShaderStages::COMPUTE, &[storage_rw()]);
			let pipe = p.kernels.get(gpu, "world light", &src, "main", &[&self.layouts[0], &self.layouts[1], &layout])?;
			let g = gpu.uniform("globals", &Globals { size: [w, h], res: [w, h], lut: self.lut, world_m: block.at, ..Default::default() });
			let none = |n| gpu.buffer(n, 256, BufferUsages::STORAGE | BufferUsages::UNIFORM | BufferUsages::COPY_DST);
			let (cams, insts, lights) = (none("cameras"), none("instances"), none("lights"));
			let out = gpu.buffer("sky", w as u64 * h as u64 * 16, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
			let camera = BindingResource::Buffer(BufferBinding { buffer: &cams, offset: 0, size: std::num::NonZeroU64::new(256) });
			let a = gpu.bind("scene", &self.layouts[0], &[g.as_entire_binding(), camera, self.heap.buf.as_entire_binding(), insts.as_entire_binding(), lights.as_entire_binding()]);
			let views = self.textures.all();
			let b = gpu.bind("pictures", &self.layouts[1], &[BindingResource::Sampler(&self.textures.linear), BindingResource::Sampler(&self.textures.near), BindingResource::TextureViewArray(&views)]);
			let e = gpu.bind("sky", &layout, &[out.as_entire_binding()]);
			gpu.checked("world light", || {
				let mut enc = gpu.encoder("sky");
				{
					let mut pass = enc.begin_compute_pass(&Default::default());
					pass.set_pipeline(&pipe);
					pass.set_bind_group(0, &a, &[0]);
					pass.set_bind_group(1, &b, &[]);
					pass.set_bind_group(2, &e, &[]);
					pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
				}
				gpu.submit(enc);
			})?;
			let px: Vec<[f32; 4]> = gpu.start_read(&out, 0, w as u64 * h as u64 * 16).with(gpu, |b| bytemuck::cast_slice(b).to_vec())?;
			let t = tables::environment(&px, w as usize, h as usize);
			let words: Vec<u32> = t.cdf.iter().map(|f| f.to_bits()).collect();
			let cdf = self.alloc(gpu, words.len() as u32)?;
			self.heap.write(gpu, cdf.at, &words);
			self.world = Some(Sky { code: c.code.clone(), params, block, cdf, size: (t.w, t.h), mean: t.mean });
		}
		let w = self.world.as_ref().unwrap();
		stage.programs.add(Role::World, &c);
		o.nodes = Some(w.block.at);
		o.side = w.mean;
		if w.mean.max_element() > 0.0 {
			(o.env_cdf, o.env_w, o.env_h) = (w.cdf.at, w.size.0, w.size.1);
		}
		Ok(())
	}

	/// The scene at a few other times: tells which objects never move against each other.
	fn probes(&mut self, p: &Prepare) -> Arc<Vec<Moment>> {
		let stamp = p.doc.stamp();
		if let Some((s, m)) = &self.probes
			&& *s == stamp
		{
			return m.clone();
		}
		let s = p.doc.active_scene();
		let (a, b) = (s.frame_start as f64, s.frame_end as f64);
		let times: Vec<f64> = if !p.eval.moves(p.doc) || !p.final_quality { vec![a] } else { [0.0, 0.11, 0.27, 0.43, 0.61, 0.83, 1.0].iter().map(|t| a + (b - a) * t).collect() };
		let m = Arc::new(p.eval.motion(p.doc, &times, &p.options));
		self.probes = Some((stamp, m.clone()));
		m
	}

	/// Positions of a bending mesh at several moments, each with a structure of its own.
	#[allow(clippy::type_complexity)]
	fn bend(&mut self, p: &Prepare, i: &Instance, n: usize, idx: u32, build: &mut Vec<(usize, Vec<BlasTriangleGeometrySizeDescriptor>, Vec<(u32, u32)>, Option<usize>)>, fresh: &mut Vec<Blas>) -> Result<(u32, u32, u32, Vec<Below>)> {
		let gpu = p.gpu;
		let (nv, nt) = (i.mesh.verts() as u32, i.mesh.indices.len() as u32);
		let normals = looks(&i.mesh).0;
		let words = n as u32 * (nv * 3 + if normals { nt * 3 } else { 0 });
		let k = (i.object, i.copy);
		if !self.bends.get(&k).is_some_and(|b| b.verts == nv && b.tris == nt && b.blas.len() == n && b.block.words >= words) {
			if let Some(b) = self.bends.remove(&k) {
				b.blas.iter().for_each(|b| b.release(&mut self.heap));
				self.heap.release(b.block);
			}
			let block = self.alloc(gpu, words)?;
			let size = size_of_mesh(nv as usize, nt as usize);
			let nothing = Soft { block: Block::default(), lo: Vec3::ZERO, hi: Vec3::ZERO };
			let blas = (0..n)
				.map(|_| {
					if !gpu.ray {
						return Ok(Below::Soft(nothing));
					}
					gpu.checked("ray tracing structure", || {
						gpu.device.create_blas(
							&CreateBlasDescriptor { label: Some("bend"), flags: AccelerationStructureFlags::PREFER_FAST_BUILD, update_mode: AccelerationStructureUpdateMode::Build },
							BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
						)
					})
					.map(Below::Hard)
				})
				.collect::<Result<Vec<_>>>()?;
			self.bends.insert(k, Bend { block, blas, verts: nv, tris: nt, used: 0 });
		}
		let steps = p.moments.len();
		let shapes: Vec<Arc<TriMesh>> = (0..n)
			.into_par_iter()
			.map(|s| {
				let m = p.moments.get(((s as f64 + 0.5) * steps as f64 / n as f64) as usize);
				m.and_then(|m| p.eval.mesh_in_motion(i, m, &p.options)).filter(|t| t.verts() == nv as usize && t.indices.len() == nt as usize && looks(t).0 == normals).unwrap_or_else(|| i.mesh.clone())
			})
			.collect();
		if gpu.ray && shapes.iter().all(|t| Skinner::takes(gpu, t)) {
			let b = self.bends.get_mut(&k).unwrap();
			b.used = self.tick;
			for (s, t) in shapes.into_iter().enumerate() {
				let s = s as u32;
				self.tasks.push(Task { mesh: t, pos: b.block.at + s * nv * 3, nrm: if normals { b.block.at + n as u32 * nv * 3 + s * nt * 3 } else { 0 }, idx, soft: false });
			}
			return Ok(self.bent(k, idx, build, fresh));
		}
		let mut data = vec![0u32; words as usize];
		let (pos, nrm) = data.split_at_mut((n as u32 * nv * 3) as usize);
		let mut nrm: Vec<&mut [u32]> = if normals { nrm.chunks_mut(nt as usize * 3).collect() } else { (0..n).map(|_| Default::default()).collect() };
		pos.par_chunks_mut(nv as usize * 3).zip(nrm.par_iter_mut()).zip(&shapes).for_each(|((pos, nrm), t)| {
			pos.copy_from_slice(bytemuck::cast_slice(&t.positions));
			if let Some(k) = t.corner_normals().filter(|_| normals) {
				nrm.copy_from_slice(k.as_flattened());
			}
		});
		let b = self.bends.get_mut(&k).unwrap();
		b.used = self.tick;
		self.heap.write(gpu, b.block.at, &data);
		if !gpu.ray {
			// the form of the first moment, with the boxes of the others
			let at = |s: usize| [soft::Part { positions: bytemuck::cast_slice(&data[s * nv as usize * 3..][..nv as usize * 3]), indices: &i.mesh.indices, place: Mat4::IDENTITY }];
			let one = soft::triangles(&at(0), None);
			let rest: Vec<_> = (1..n).into_par_iter().map(|s| soft::triangles(&at(s), Some(&one.1))).collect();
			let old = std::mem::take(&mut b.blas);
			old.iter().for_each(|b| b.release(&mut self.heap));
			let at = b.block.at;
			let new = std::iter::once(&one).chain(&rest).map(|(w, t)| self.soft(gpu, w, t).map(Below::Soft)).collect::<Result<Vec<_>>>()?;
			self.bends.get_mut(&k).unwrap().blas = new.clone();
			return Ok((at, nv, nt, new));
		}
		Ok(self.bent(k, idx, build, fresh))
	}
	/// Structures of a bending mesh, to be built once its vertices are there.
	#[allow(clippy::type_complexity)]
	fn bent(&self, k: (Id<Object>, u64), idx: u32, build: &mut Vec<(usize, Vec<BlasTriangleGeometrySizeDescriptor>, Vec<(u32, u32)>, Option<usize>)>, fresh: &mut Vec<Blas>) -> (u32, u32, u32, Vec<Below>) {
		let b = &self.bends[&k];
		for (s, x) in b.blas.iter().enumerate() {
			let Below::Hard(x) = x else { continue };
			build.push((fresh.len(), vec![size_of_mesh(b.verts as usize, b.tris as usize)], vec![(b.block.at + s as u32 * b.verts * 3, idx)], None));
			fresh.push(x.clone());
		}
		(b.block.at, b.verts, b.tris, b.blas.clone())
	}

	#[allow(clippy::too_many_arguments)]
	fn lights(&mut self, p: &Prepare, stage: &mut Stage, params: &mut Vec<u32>, fix: &mut Vec<usize>, list: &[&Instance], order: &[usize], compiled: &[Arc<Program>], seen: &FxHashMap<Option<Id<Material>>, usize>) -> Result<()> {
		let doc = &p.scene.doc;
		let mut recs: Vec<(LightRec, f32, Option<(Arc<Program>, [f32; 16])>)> = Vec::new();
		let mut windows: Vec<LightRec> = Vec::new();
		// how much of the scene the sun and the sky can light
		let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
		for i in list {
			for k in 0..8 {
				let c = Vec3::new([i.mesh.bounds.0.x, i.mesh.bounds.1.x][k & 1], [i.mesh.bounds.0.y, i.mesh.bounds.1.y][k >> 1 & 1], [i.mesh.bounds.0.z, i.mesh.bounds.1.z][k >> 2]);
				let q = i.matrix.transform_point3(c);
				lo = lo.min(q);
				hi = hi.max(q);
			}
		}
		// fog of the world has an end, so that the sun and the sky get through
		stage.reach = if list.is_empty() { 100.0 } else { (hi - lo).length() * 4.0 }.max(1e-3);
		let disk = if list.is_empty() { 1.0 } else { std::f32::consts::PI * ((hi - lo).length() * 0.5).powi(2) };
		for l in &p.scene.lights {
			let d = doc.lights.get(l.light).unwrap();
			let portal = d.portal && d.kind == LightKind::Area;
			if !portal && d.power * d.tint().max_element() <= 0.0 {
				continue;
			}
			let (_, r, pos) = r3d_core::decompose(l.matrix);
			let scale = Vec3::new(l.matrix.x_axis.truncate().length(), l.matrix.y_axis.truncate().length(), 1.0);
			let (x, y, z) = (r.x_axis, r.y_axis, r.z_axis);
			let (hx, hy) = ((d.size_x * scale.x * 0.5).max(1e-6), (if d.shape == r3d_core::AreaShape::Disk && d.kind == LightKind::Area && d.size_y <= 0.0 { d.size_x } else { d.size_y } * scale.y * 0.5).max(1e-6));
			let mut o = LightRec { pos: pos.to_array(), diffuse: d.diffuse_factor, specular: d.specular_factor, volume: d.volume_factor, flags: d.visible_camera as u32 | (d.cast_shadow as u32) << 1 | doc.objects.get(l.object).map_or(0, |o| p.group(&o.light_group)) << 8, ..Default::default() };
			if portal {
				o.kind = if d.shape == r3d_core::AreaShape::Disk { 4 } else { 3 };
				o.u = (x / hx).to_array();
				o.v = (y / hy).to_array();
				o.hu = (x * hx).to_array();
				o.hv = (y * hy).to_array();
				o.area = hx * hy * if o.kind == 4 { std::f32::consts::PI } else { 4.0 };
				o.n = (-z).to_array();
				windows.push(o);
				continue;
			}
			if d.soft_falloff && d.radius > 0.0 && matches!(d.kind, LightKind::Point | LightKind::Spot) {
				o.flags |= 4;
			}
			let set = |o: &mut LightRec| {
				o.u = (x / hx).to_array();
				o.v = (y / hy).to_array();
				o.hu = (x * hx).to_array();
				o.hv = (y * hy).to_array();
				o.area = 4.0 * hx * hy;
			};
			let color = d.tint() * d.power;
			let lum = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
			let power = match d.kind {
				LightKind::Card => {
					o.kind = 0;
					set(&mut o);
					o.n = z.to_array();
					o.a = d.feather.max(1e-4);
					o.b = d.core;
					o.color = color.to_array();
					o.radius = 1.0;
					lum(color) * o.area * std::f32::consts::PI
				}
				LightKind::Area => {
					o.kind = if d.shape == r3d_core::AreaShape::Disk { 4 } else { 3 };
					set(&mut o);
					if o.kind == 4 {
						o.area *= std::f32::consts::FRAC_PI_4;
					}
					// shines along -Z
					o.n = (-z).to_array();
					o.a = d.spread * 0.5;
					// brighter as the beam gets narrower: the power stays the same
					o.b = if o.a >= 1.57 { 1.0 } else { 1.0 / (1.0 - o.a / o.a.tan()).max(1e-4) };
					// all of the power leaves the front, evenly like from paper
					o.color = (color * std::f32::consts::FRAC_1_PI / o.area).to_array();
					o.radius = 1.0;
					lum(color)
				}
				LightKind::Point | LightKind::Spot => {
					o.kind = if d.kind == LightKind::Spot { 2 } else { 1 };
					o.radius = d.radius;
					o.n = (-z).to_array();
					let half = (d.spot_size * 0.5).cos();
					o.a = half;
					o.b = half + (1.0 - half) * d.spot_blend.max(1e-3);
					let k = l.matrix.z_axis.truncate().length();
					if o.kind == 2 && ((k / scale.x - 1.0).abs() > 1e-4 || (k / scale.y - 1.0).abs() > 1e-4) {
						o.flags |= 8;
					}
					(o.u, o.v) = ((x * k / scale.x).to_array(), (y * k / scale.y).to_array());
					// radiance of the ball, or intensity of a source without size
					let k = 1.0 / (4.0 * std::f32::consts::PI);
					o.color = (color * if d.radius > 0.0 { k / (std::f32::consts::PI * d.radius * d.radius) } else { k }).to_array();
					o.area = 1.0;
					lum(color)
				}
				LightKind::Sun => {
					o.kind = 5;
					o.n = (-z).to_array();
					let half = (d.angle * 0.5).clamp(0.0, 1.5);
					o.radius = if half > 1e-5 { half } else { 0.0 };
					o.a = half.cos();
					let solid = 2.0 * std::f32::consts::PI * (1.0 - half.cos());
					o.area = 1.0 / solid.max(1e-12);
					o.color = (color * if o.radius > 0.0 { 1.0 / (std::f32::consts::PI * half.sin().powi(2)) } else { 1.0 }).to_array();
					lum(color) * disk
				}
			};
			let nodes = shader::output_node(&d.nodes, shader::Target::Light).is_some().then(|| Arc::new(shader::compile_light(doc, &d.nodes, shader::Options { inline: false, blend: true }, true)));
			if let Some(c) = &nodes {
				self.errors.extend(c.errors.iter().map(|e| format!("light '{}': {e}", d.name)));
			}
			let lamp = nodes.map(|c| {
				let mut m = [0.0f32; 16];
				for (k, v) in [l.matrix.x_axis, l.matrix.y_axis, l.matrix.z_axis].iter().enumerate() {
					m[k * 3..k * 3 + 3].copy_from_slice(&v.truncate().to_array());
				}
				m[9] = 0.5 / (d.spot_size * 0.5).tan().max(1e-6);
				if let Some(x) = doc.objects.get(l.object) {
					m[10..14].copy_from_slice(&x.color.to_array());
					m[14] = x.pass_index as f32;
				}
				m[15] = l.random;
				(c, m)
			});
			recs.push((o, power.max(1e-9), lamp));
		}
		let sky = doc.worlds.get(doc.active_scene().world).filter(|w| w.kind == WorldKind::Sky && w.sun_intensity > 0.0 && w.sun_elevation > -0.01);
		if let Some(w) = sky {
			let (n, c) = crate::sky::sun(w);
			let half = 0.00465f32;
			let solid = 2.0 * std::f32::consts::PI * (1.0 - half.cos());
			let e = c * w.sun_intensity * w.strength;
			let color = (e / (std::f32::consts::PI * half.sin().powi(2))).to_array();
			recs.push((LightRec { kind: 5, n: (-n).to_array(), a: half.cos(), radius: half, area: 1.0 / solid, color, diffuse: 1.0, specular: 1.0, volume: 1.0, flags: 3 | p.group(&w.light_group) << 8, ..Default::default() }, e.max_element() * disk, None));
		}
		recs.sort_by_key(|r| r.0.kind != 0);
		stage.cards = recs.iter().filter(|r| r.0.kind == 0).count() as u32;

		if recs.iter().any(|r| r.2.is_some()) {
			let at = params.len();
			stage.light_nodes = at as u32;
			params.resize(at + recs.len() * 18, 0); // LAMP_WORDS
			for (i, r) in recs.iter().enumerate() {
				if let Some((c, m)) = &r.2 {
					let k = at + i * 18;
					params[k + 1] = self.own(p.gpu, doc, c, params)?;
					fix.push(k + 1);
					params[k] = stage.programs.add(Role::Light, c) + 1;
					params[k + 2..k + 18].copy_from_slice(&m.map(f32::to_bits));
				}
			}
		}

		// ---- glowing meshes
		let mut glow: Vec<([Vec3; 3], Vec3, u32)> = Vec::new();
		if compiled.iter().any(|c| c.uses & uses::EMIT != 0) {
			let strength: FxHashMap<Option<Id<Material>>, Option<Vec3>> = seen.iter().filter(|(_, c)| compiled[**c].uses & uses::EMIT != 0).map(|(m, _)| (*m, m.and_then(|m| doc.materials.get(m)).and_then(|m| even_glow(&m.nodes)))).collect();
			for (k, i) in order.iter().map(|k| list[*k]).enumerate() {
				let e: Vec<Option<Vec3>> = i.materials.iter().map(|m| strength.get(m).copied().unwrap_or(Some(Vec3::ZERO))).collect();
				if e.iter().any(|e| e.is_none()) || e.iter().all(|e| *e == Some(Vec3::ZERO)) || glow.len() + i.mesh.indices.len() > 400_000 {
					continue;
				}
				stage.insts[k].light = 1.0;
				let group = stage.insts[k].flags >> 8;
				for (t, v) in i.mesh.indices.iter().enumerate() {
					let c = e[(i.mesh.slot(t) as usize).min(e.len() - 1)].unwrap();
					if c != Vec3::ZERO {
						glow.push((v.map(|v| i.matrix.transform_point3(i.mesh.positions[v as usize])), c, group));
					}
				}
			}
		}
		let lum = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
		let weights: Vec<f32> = glow.iter().map(|(v, c, _)| (v[1] - v[0]).cross(v[2] - v[0]).length() * 0.5 * lum(*c)).collect();
		let total: f64 = weights.iter().map(|w| *w as f64).sum();
		if total > 0.0 {
			stage.emitters = params.len() as u32;
			stage.emitter_count = glow.len() as u32;
			let mut run = 0.0;
			for ((v, c, group), w) in glow.iter().zip(&weights) {
				run += *w as f64;
				let (e1, e2) = (v[1] - v[0], v[2] - v[0]);
				let mut r = [0f32; 16];
				r[..3].copy_from_slice(&v[0].to_array());
				r[3..6].copy_from_slice(&e1.to_array());
				r[6..9].copy_from_slice(&e2.to_array());
				r[9..12].copy_from_slice(&c.to_array());
				r[12] = (run / total) as f32;
				r[13] = (lum(*c) as f64 / total) as f32;
				r[14] = f32::from_bits(*group);
				params.extend(r.map(f32::to_bits));
			}
			stage.insts.iter_mut().filter(|i| i.light > 0.0).for_each(|i| i.light = (1.0 / total) as f32);
		}

		// ---- the world
		static NONE: std::sync::LazyLock<WorldData> = std::sync::LazyLock::new(|| WorldData { color: Vec3::ZERO, ..Default::default() });
		let w = doc.worlds.get(doc.active_scene().world).unwrap_or(&NONE);
		let k = w.strength;
		let mut o = WorldRec { back: w.backdrop, backdrop: w.use_backdrop, tilt: w.backdrop_tilt, halo: w.halo, env: w.color * k, top: w.top * k, side: w.side * k, low: w.low * k, ..Default::default() };
		if w.kind != WorldKind::Studio {
			(o.top, o.side, o.low) = (o.env, o.env, o.env);
		}
		o.fog = w.fog_color * w.fog_density;
		o.fog_g = w.fog_anisotropy;
		let mut sky_power = 0.0;
		match w.kind {
			WorldKind::Studio => o.studio = true,
			WorldKind::Hdri | WorldKind::Sky => {
				let made;
				let img = if w.kind == WorldKind::Sky {
					made = crate::sky::image(w);
					Some((&*made, w.sun_elevation.to_bits() ^ w.sun_rotation.to_bits().rotate_left(9) ^ w.turbidity.to_bits().rotate_left(17)))
				} else {
					doc.images.get(w.image).map(|i| (i, 0))
				};
				if let Some((img, salt)) = img
					&& let Some(tex) = self.textures.image(p.gpu, img)?
				{
					let key = (pixels_key(img), salt);
					if !self.env.contains_key(&key) {
						let (px, iw, ih) = linear_pixels(img);
						let t = tables::environment(&px, iw, ih);
						let words: Vec<u32> = t.cdf.iter().map(|f| f.to_bits()).collect();
						let b = self.alloc(p.gpu, words.len() as u32)?;
						self.heap.write(p.gpu, b.at, &words);
						self.env.insert(key, (b, t.w, t.h, t.mean));
					}
					let (b, ew, eh, mean) = self.env[&key];
					o.env_tex = Some(tex);
					(o.env_cdf, o.env_w, o.env_h) = (b.at, ew, eh);
					o.env = Vec3::splat(k);
					o.turn = w.rotation / std::f32::consts::TAU;
					o.side = mean * k;
					sky_power = lum(mean) * k * std::f32::consts::PI * disk;
				}
			}
			_ => {}
		}

		if let Some(t) = doc.worlds.get(doc.active_scene().world).map(|w| &w.nodes)
			&& let Some(n) = shader::output_node(t, shader::Target::World)
		{
			if t.input_link(n.id, "Surface").is_some() {
				(o.studio, o.env_tex, o.env_w) = (false, None, 0);
				self.world_nodes(p, t, stage, &mut o)?;
				sky_power = lum(o.side) * std::f32::consts::PI * disk;
			}
			if let Some(c) = shader::compile_volume(doc, t, shader::Options::default(), true) {
				self.errors.extend(c.errors.iter().map(|e| format!("volume of the world: {e}")));
				let at = self.own(p.gpu, doc, &c, params)?;
				let program = stage.programs.add(Role::Volume, &c);
				stage.volumes = true;
				stage.vol_world = params.len() as u32;
				fix.push(params.len() + 1);
				params.extend([program, at, (stage.reach / 192.0).to_bits(), even(&c.code) as u32, 0]);
			}
		}

		// ---- how often each light is asked
		let mut open_power = 0.0;
		if !windows.is_empty() {
			// what comes in is no more than what the openings let through
			let glow = lum(if sky_power > 0.0 { o.side } else { (o.top + o.side + o.low) / 3.0 }) * std::f32::consts::PI;
			open_power = glow * disk.min(windows.iter().map(|w| w.area).sum());
			sky_power = sky_power.min(open_power);
		}
		let layered = stage.programs.uses & (uses::DIFFUSE | uses::DIELECTRIC | uses::COAT | uses::SHEEN | uses::SSS) != 0 || o.fog != Vec3::ZERO || stage.volumes;
		stage.nee = recs.len() as u32 > stage.cards || total > 0.0 || sky_power > 0.0 || open_power > 0.0 || (stage.cards > 0 && (layered || stage.catcher));
		let mut all: Vec<f32> = recs.iter().map(|r| r.1).collect();
		all.push(open_power);
		all.push(sky_power);
		all.push((total * std::f64::consts::PI) as f32);
		let sum: f32 = all.iter().sum::<f32>().max(1e-20);
		let there = all.iter().filter(|a| **a > 0.0).count().max(1) as f32;
		let pick = |x: f32| if x > 0.0 { 0.5 * x / sum + 0.5 / there } else { 0.0 };
		o.env_pick = pick(sky_power);
		stage.emit_pick = pick(all[all.len() - 1]);
		let mut run = o.env_pick + stage.emit_pick + pick(open_power);
		for (r, w, _) in &mut recs {
			r.pick = pick(*w);
			run += r.pick;
			r.cdf = run;
		}
		if let Some(l) = recs.last_mut() {
			l.0.cdf = 2.0;
		}
		stage.lights = recs.into_iter().map(|r| r.0).collect();
		if open_power > 0.0 {
			(windows[0].pick, windows[0].cdf) = (pick(open_power), windows.len() as f32);
			stage.windows = windows;
		}
		stage.world = o;
		Ok(())
	}
}

/// A value an Attribute node asks an object (`o:name`) or whatever placed it (`i:name`) for. Copies have the colour of what placed them.
fn carried(doc: &Document, i: &Instance, name: &str) -> Option<[f32; 4]> {
	let (placed, name) = (name.starts_with("i:"), &name[2..]);
	let given = i.given.as_ref().filter(|_| placed).and_then(|g| g.get(name)).map(|v| v.to_array());
	given.or_else(|| shader::own_value(doc.objects.get(if placed || name == "color" { i.root } else { i.object })?, name))
}
/// Does a volume program give the same everywhere? It does when it never looks at its place.
fn even(code: &str) -> bool {
	// a mesh has no grids
	let code = code.replace("vol_grid(s,", "");
	!["(*s)", "(s,", "(s)", ", s)", ", s,", "&s"].iter().any(|k| code.lines().filter(|l| !l.starts_with("fn vol_@@")).any(|l| l.contains(k)))
}
thread_local! {
	static SMOKE: std::cell::RefCell<Option<Arc<Program>>> = const { std::cell::RefCell::new(None) };
}
/// What a volume without a material is made of.
fn plain_smoke() -> Arc<Program> {
	let d = r3d_core::defs::def(r3d_core::defs::DefKind::Node, "volume_principled").expect("volume node");
	let mut t = r3d_core::NodeTree::new(r3d_core::TreeKind::Shader);
	let a = t.add(r3d_core::Node { kind: d.id.clone(), name: d.label.clone(), params: d.defaults(), inputs: d.default_inputs(), ..Default::default() });
	let b = t.add(r3d_core::Node { kind: "output_material".into(), name: "Output".into(), ..Default::default() });
	t.link(a, &d.outputs[0].name, b, "Volume", false);
	Arc::new(shader::compile_volume(&Document::default(), &t, shader::Options::default(), true).unwrap_or_default())
}
/// Is a place inside a closed mesh? Rays leave it an odd number of times.
fn within(m: &TriMesh, p: Vec3) -> bool {
	if p.cmplt(m.bounds.0).any() || p.cmpgt(m.bounds.1).any() {
		return false;
	}
	let d = Vec3::new(0.5377, 0.2613, 0.8016);
	let hits = |t: &[u32; 3]| {
		let [a, b, c] = t.map(|i| m.positions[i as usize]);
		let (e1, e2) = (b - a, c - a);
		let q = d.cross(e2);
		let k = e1.dot(q);
		if k.abs() < 1e-20 {
			return false;
		}
		let s = p - a;
		let u = s.dot(q) / k;
		let r = s.cross(e1);
		let v = d.dot(r) / k;
		u >= 0.0 && v >= 0.0 && u + v <= 1.0 && e2.dot(r) / k > 0.0
	};
	m.indices.par_iter().filter(|t| hits(t)).count() % 2 == 1
}

/// Emission of a material when it is the same everywhere.
fn even_glow(t: &r3d_core::NodeTree) -> Option<Vec3> {
	let mut sum = Vec3::ZERO;
	for n in &t.nodes {
		let (c, s) = match n.kind.as_str() {
			"emission" => ("Color", "Strength"),
			"bsdf_principled" => ("Emission Color", "Emission Strength"),
			"thin_guide" | "group" => return Some(Vec3::ZERO),
			"mix_shader" | "add_shader" => return Some(Vec3::ZERO),
			_ => continue,
		};
		if t.input_link(n.id, s).is_some() || t.input_link(n.id, c).is_some() {
			return Some(Vec3::ZERO);
		}
		let get = |k: &str, d: Vec3| n.inputs.get(k).map(|v| v.vec3()).unwrap_or(d);
		let k = n.inputs.get(s).map(|v| v.f32()).unwrap_or(if n.kind == "emission" { 1.0 } else { 0.0 });
		sum += get(c, Vec3::ONE) * k;
	}
	Some(sum)
}
pub fn deformable(doc: &Document, o: Id<Object>) -> bool {
	doc.objects.get(o).is_some_and(|o| !o.modifiers.is_empty() || o.data_id::<r3d_core::Mesh>().and_then(|m| doc.meshes.get(m)).is_some_and(|m| m.shape_keys.len() > 1))
}
fn size_of_mesh(v: usize, t: usize) -> BlasTriangleGeometrySizeDescriptor {
	BlasTriangleGeometrySizeDescriptor { vertex_format: VertexFormat::Float32x3, vertex_count: v as u32, index_format: Some(IndexFormat::Uint32), index_count: Some(t as u32 * 3), flags: AccelerationStructureGeometryFlags::OPAQUE }
}
/// Places inside a structure as Metal reads them: wgpu 30 turns those of whole instances round, but hands these on as they are.
fn columns(m: Mat4) -> [f32; 12] {
	std::array::from_fn(|i| m.col(i / 3)[i % 3])
}
/// First three rows, as the hardware wants them.
pub fn rows(m: Mat4) -> [f32; 12] {
	let t = m.transpose().to_cols_array();
	t[..12].try_into().unwrap()
}

/// Smoke in a box that has room for how far it goes in `k` units of its speed.
fn reach(i: &Instance, g: &Grid, k: f32) -> Instance {
	let far = g.data.par_chunks_exact(3).map(|v| Vec3::new(v[0], v[1], v[2]).abs()).filter(|v| v.is_finite()).reduce(|| Vec3::ZERO, Vec3::max) * k.abs();
	let (lo, hi) = (i.mesh.bounds.0 - far, i.mesh.bounds.1 + far);
	let mut m = r3d_geom::prim::cube(1.0);
	let (a, b) = m.bounds().unwrap();
	m.positions = m.positions.iter().map(|p| lo + (*p - a) / (b - a) * (hi - lo)).collect::<Vec<_>>().into();
	Instance { mesh: Arc::new(TriMesh::new(&m)), ..i.clone() }
}

/// Copies that go ways of their own while the shutter is open, as particles and what nodes place do: where they are then.
/// Empty when there are none. The scene is looked at three times, and between them the copies turn and glide evenly.
fn ways(list: &[&Instance], p: &Prepare) -> Vec<Option<Vec<Mat4>>> {
	let (Some(a), Some(b)) = (p.moments.first(), p.moments.last()) else { return Vec::new() };
	let mut asked: FxHashMap<Id<Object>, bool> = FxHashMap::default();
	let mut other = |r: Id<Object>| {
		*asked.entry(r).or_insert_with(|| {
			deformable(&p.scene.doc, r) && {
				let g = |m: &Moment| p.eval.geometry(&m.doc, &m.world, r, &p.options);
				match (g(a), g(b)) {
					(Some(a), Some(b)) => !Arc::ptr_eq(&a, &b),
					_ => true,
				}
			}
		})
	};
	let doubtful: Vec<bool> = list.iter().map(|i| i.copy != 0 && (other(i.root) || i.object != i.root && a.world.matrix(i.object) != b.world.matrix(i.object))).collect();
	let count = doubtful.iter().filter(|d| **d).count();
	if count == 0 {
		return Vec::new();
	}
	let steps: Vec<FxHashMap<_, Mat4>> = [a, &p.moments[p.moments.len() / 2], b]
		.iter()
		.map(|m| {
			let s = p.eval.evaluate(m.doc.clone(), &Options { time: m.time, ..p.options });
			s.instances.iter().filter(|i| i.copy != 0).map(|i| (i.who(), s.world.matrix(i.root).inverse() * i.matrix)).collect()
		})
		.collect();
	let near = |a: Mat4, b: Mat4| a.abs_diff_eq(b, 1e-6 * (1.0 + a.w_axis.abs().max_element()));
	let n = p.moments.len().min(((1 << 20) / count).max(8));
	list.par_iter()
		.zip(&doubtful)
		.map(|(i, d)| {
			if !d {
				return None;
			}
			let k: Vec<Mat4> = steps.iter().map(|s| s.get(&i.who()).copied()).collect::<Option<_>>()?;
			if near(k[0], k[1]) && near(k[1], k[2]) {
				return None;
			}
			Some(
				(0..n)
					.map(|s| {
						let m = &p.moments[((s as f64 + 0.5) * p.moments.len() as f64 / n as f64) as usize];
						let t = ((m.time - a.time) / (b.time - a.time).max(1e-9) * 2.0) as f32;
						let j = (t as usize).min(1);
						m.world.matrix(i.root) * glide(k[j], k[j + 1], t - j as f32)
					})
					.collect(),
			)
		})
		.collect()
}
/// Between two places: turning evenly, unless they are slanted.
fn glide(a: Mat4, b: Mat4, t: f32) -> Mat4 {
	let (x, y) = (a.to_scale_rotation_translation(), b.to_scale_rotation_translation());
	let whole = |m: Mat4, p: (Vec3, glam::Quat, Vec3)| m.abs_diff_eq(Mat4::from_scale_rotation_translation(p.0, p.1, p.2), 1e-4 * (1.0 + m.w_axis.abs().max_element()));
	if whole(a, x) && whole(b, y) { Mat4::from_scale_rotation_translation(x.0.lerp(y.0, t), x.1.slerp(y.1, t), x.2.lerp(y.2, t)) } else { a * (1.0 - t) + b * t }
}

struct Set {
	/// index into the instances and the place relative to the group
	members: Vec<(usize, Mat4)>,
	mask: u8,
	bends: bool,
}
/// Sort instances into sets that move as one, with the transform of each set at every moment.
fn groups(list: &[&Instance], bend: &[bool], ways: &[Option<Vec<Mat4>>], p: &Prepare, probes: &[Moment], doc: &Document) -> (Vec<Set>, Vec<Vec<Mat4>>) {
	let mask = |o: &Object| o.visible_camera as u8 | (o.visible_diffuse as u8) << 1 | (o.visible_glossy as u8) << 2 | (o.visible_transmission as u8) << 3 | (o.visible_shadow as u8) << 4 | (o.visible_volume as u8) << 5 | 0xc0;
	let now = &p.scene.world;
	let moving = |r: Id<Object>, w: &r3d_eval::World| w.matrix(r) != now.matrix(r);
	// movement of a root object since the reference moment
	struct Track {
		delta: Vec<Mat4>,
		at: Mat4,
		still: bool,
	}
	let start = &probes[0].world;
	let mut roots: FxHashMap<Id<Object>, Track> = FxHashMap::default();
	for i in list {
		roots.entry(i.root).or_insert_with(|| {
			let still = !p.moments.iter().any(|m| moving(i.root, &m.world)) && !probes.iter().any(|m| moving(i.root, &m.world));
			let inv = start.matrix(i.root).inverse();
			let delta = if still { vec![Mat4::IDENTITY] } else { probes.iter().skip(1).map(|m| &m.world).chain(p.moments.iter().map(|m| &m.world)).chain([now]).map(|w| w.matrix(i.root) * inv).collect() };
			Track { delta, at: start.matrix(i.root) * now.matrix(i.root).inverse(), still }
		});
	}
	let mut count: FxHashMap<u64, usize> = FxHashMap::default();
	for i in list {
		*count.entry(i.mesh.key).or_default() += 1;
	}
	let mut sets: Vec<Set> = Vec::new();
	let mut leads: Vec<(Id<Object>, u8, usize, usize)> = Vec::new();
	let mut motion = Vec::new();
	let shutter = |r: Id<Object>, m: Mat4| -> Vec<Mat4> {
		// a transform per moment, or a single one when nothing happens
		if p.moments.iter().any(|x| moving(r, &x.world)) {
			let inv = now.matrix(r).inverse();
			p.moments.iter().map(|x| x.world.matrix(r) * inv * m).collect()
		} else {
			vec![m]
		}
	};
	for (k, i) in list.iter().enumerate() {
		let mk = doc.objects.get(i.object).map(mask).unwrap_or(0xff);
		let n = i.mesh.indices.len();
		let c = count[&i.mesh.key];
		if let Some(w) = ways.get(k).and_then(|w| w.as_ref()) {
			sets.push(Set { members: vec![(k, Mat4::IDENTITY)], mask: mk, bends: bend[k] });
			motion.push(w.clone());
			continue;
		}
		// what bends is built anew for every frame, and must not take everything that stands still along
		let alone = bend[k] || !p.final_quality || (c > 4 && n * c > 200_000) || (n > 20_000 && deformable(doc, i.object)) || !i.matrix.is_finite();
		if alone {
			sets.push(Set { members: vec![(k, Mat4::IDENTITY)], mask: mk, bends: bend[k] });
			motion.push(shutter(i.root, i.matrix));
			continue;
		}
		let t = &roots[&i.root];
		let local = if t.still { i.matrix } else { t.at * i.matrix };
		let same = |r: &Id<Object>| {
			let o = &roots[r];
			*r == i.root || (o.still && t.still) || (!o.still && !t.still && o.delta.iter().zip(&t.delta).all(|(a, b)| a.abs_diff_eq(*b, 3e-6 * (1.0 + a.w_axis.abs().max_element()))))
		};
		match leads.iter_mut().find(|l| l.1 == mk && l.3 < 4_000_000 && same(&l.0)) {
			Some(l) => {
				sets[l.2].members.push((k, local));
				l.3 += n;
			}
			None => {
				leads.push((i.root, mk, sets.len(), n));
				sets.push(Set { members: vec![(k, local)], mask: mk, bends: false });
				// the group moves by what its leader has moved since the reference moment
				motion.push(if t.still { vec![Mat4::IDENTITY] } else { shutter(i.root, now.matrix(i.root) * start.matrix(i.root).inverse()) });
			}
		}
	}
	(sets, motion)
}

/// Whether a mesh has what a material reads under this name.
fn has(m: &TriMesh, name: &str) -> bool {
	m.attr(name).is_some() || matches!(name, "pointiness" | "island_random")
}
/// What a material reads under this name. How far the mesh sticks out is worked out here.
fn data(m: &TriMesh, name: &str) -> Option<Vec<[Vec4; 3]>> {
	m.attribute(name).or_else(|| {
		if name == "island_random" {
			return Some(islands(m));
		}
		let l = (name == "pointiness").then(|| r3d_geom::normals::pointiness(&m.src))?;
		Some(m.indices.par_iter().map(|t| t.map(|v| Vec4::splat(l[v as usize]))).collect())
	})
}
impl Kept {
	fn new(m: &TriMesh, attrs: &[String]) -> Kept {
		// (nobody asks for the normals of a mesh that the card moves)
		let normals = if m.normals.ready() && let Some(Normals::Vertex(n)) = &*m.normals { Some(n.clone()) } else { None };
		Kept { shaded: looks(m).0, normals, uvs: m.uvs.clone(), slots: m.slots.clone(), attrs: attrs.iter().filter(|n| has(m, n)).cloned().collect() }
	}
	/// Does a mesh with the same triangles have the same kinds of data?
	fn fits(&self, m: &TriMesh, attrs: &[String]) -> bool {
		self.shaded == looks(m).0 && self.uvs.is_some() == m.uvs.is_some() && self.slots.is_empty() == m.slots.is_empty() && attrs.iter().filter(|n| has(m, n)).eq(&self.attrs)
	}
	/// Write what is different.
	fn renew(&mut self, gpu: &Gpu, heap: &Heap, m: &TriMesh, at: [u32; 7], slots: usize) {
		heap.write(gpu, at[1], bytemuck::cast_slice(&m.positions));
		let same = matches!((&self.normals, &*m.normals), (Some(a), Some(Normals::Vertex(b))) if a.same(b));
		if !same && let Some(n) = m.corner_normals() {
			heap.write(gpu, at[2], n.as_flattened());
		}
		if let Some(u) = m.uvs.as_ref().filter(|u| self.uvs.as_ref().is_none_or(|o| !o.same(u))) {
			heap.write(gpu, at[3], bytemuck::cast_slice(u.as_flattened()));
		}
		if !m.slots.is_empty() && !m.slots.same(&self.slots) {
			let top = slots.max(1) as u32 - 1;
			heap.write(gpu, at[4], &m.slots.iter().map(|s| (*s).min(top)).collect::<Vec<_>>());
		}
		let mut o = at[6] + 1 + self.attrs.len() as u32 * 2;
		for n in &self.attrs {
			let v = data(m, n).unwrap();
			heap.write(gpu, o, bytemuck::cast_slice(v.as_flattened()));
			o += v.len() as u32 * 12;
		}
		*self = Kept::new(m, &std::mem::take(&mut self.attrs));
	}
}
/// A random number for every piece of the mesh that hangs together: it belongs to the root that a
/// union by rank along the edges ends at.
fn islands(m: &TriMesh) -> Vec<[Vec4; 3]> {
	fn root(up: &mut [u32], mut x: u32) -> u32 {
		while up[x as usize] != x {
			up[x as usize] = up[up[x as usize] as usize];
			x = up[x as usize];
		}
		x
	}
	let n = m.verts();
	let (mut up, mut rank): (Vec<u32>, Vec<u8>) = ((0..n as u32).collect(), vec![0; n]);
	for [a, b] in m.src.edges.iter().copied().chain(m.indices.iter().flat_map(|t| [[t[0], t[1]], [t[1], t[2]]])) {
		let (mut x, mut y) = (root(&mut up, a), root(&mut up, b));
		if x != y {
			if rank[x as usize] < rank[y as usize] {
				(x, y) = (y, x);
			}
			up[y as usize] = x;
			rank[x as usize] += (rank[x as usize] == rank[y as usize]) as u8;
		}
	}
	m.indices.iter().map(|t| [Vec4::splat(unit(jenkins([root(&mut up, t[0])]))); 3]).collect()
}
/// Mesh data as words, with offsets relative to the start (`u32::MAX` = absent).
/// `bare`: vertices and normals are elsewhere.
fn pack_mesh(m: &TriMesh, radius: &[f32], attrs: &[String], bare: bool) -> (Vec<u32>, [u32; 7]) {
	let mut w: Vec<u32> = Vec::with_capacity(m.verts() * 3 + m.indices.len() * 10);
	let mut at = [u32::MAX; 7];
	if !bare {
		at[1] = 0;
		w.extend_from_slice(bytemuck::cast_slice(&m.positions));
	}
	at[0] = w.len() as u32;
	w.extend_from_slice(m.indices.as_flattened());
	if !bare && let Some(n) = m.corner_normals() {
		at[2] = w.len() as u32;
		w.extend_from_slice(n.as_flattened());
	}
	if let Some(u) = &m.uvs {
		at[3] = w.len() as u32;
		w.extend_from_slice(bytemuck::cast_slice(u.as_flattened()));
	}
	if !m.slots.is_empty() {
		at[4] = w.len() as u32;
		// a face may name a slot the object does not have
		let top = radius.len().max(1) as u32 - 1;
		w.extend(m.slots.iter().map(|s| (*s).min(top)));
	}
	if radius.iter().any(|r| *r > 0.0) {
		let r: Vec<f32> = (0..m.indices.len()).map(|t| radius[(m.slot(t) as usize).min(radius.len() - 1)]).collect();
		let e = edges::table(m, &r);
		if !e.list.is_empty() {
			let recs = w.len() as u32;
			for [a, ab, n] in &e.edges {
				let k = 1.0 / ab.length_squared().max(1e-30);
				w.extend([a.x, a.y, a.z, ab.x, ab.y, ab.z, n.x, n.y, n.z, k].map(f32::to_bits));
			}
			at[5] = w.len() as u32;
			w.push(0);
			w.extend_from_slice(&e.start);
			let list = w.len() as u32;
			w[at[5] as usize] = list;
			w.extend(e.list.iter().map(|i| recs + i * 10));
		}
	}
	let found: Vec<(u32, Vec<[Vec4; 3]>)> = attrs.iter().filter_map(|n| Some((shader::attr_key(n), data(m, n)?))).collect();
	if !found.is_empty() {
		at[6] = w.len() as u32;
		w.push(found.len() as u32);
		let mut o = w.len() as u32 + found.len() as u32 * 2;
		for (k, v) in &found {
			w.extend([*k, o]);
			o += v.len() as u32 * 12;
		}
		for (_, v) in &found {
			w.extend_from_slice(bytemuck::cast_slice(v.as_flattened()));
		}
	}
	(w, at)
}
fn relocate(w: &mut [u32], base: u32, at: [u32; 7]) {
	if at[5] != 0 {
		let t = (at[5] - base) as usize;
		let list = w[t] as usize;
		w[t] += base;
		let end = if at[6] != 0 { (at[6] - base) as usize } else { w.len() };
		w[list..end].iter_mut().for_each(|x| *x += base);
	}
	if at[6] != 0 {
		let t = (at[6] - base) as usize;
		for k in 0..w[t] as usize {
			w[t + 2 + k * 2] += base;
		}
	}
}

/// Pictures on the graphics card, by the pixels they were made from.
pub struct Textures {
	slots: Vec<Slot>,
	map: FxHashMap<usize, u32>,
	pub epoch: u32,
	pub linear: Sampler,
	pub near: Sampler,
	blank: TextureView,
}
struct Slot {
	tex: wgpu::Texture,
	view: TextureView,
	/// held on to: another array could get the same address otherwise
	from: Pixels,
	space: r3d_core::ColorSpace,
	/// the only image that uses it, so new pixels of that image may take its place
	owner: Id<Image>,
}
fn pixels_key(i: &Image) -> usize {
	match &i.pixels {
		Pixels::None => i.generated_color.to_array().iter().fold(1, |k, v| (k as u64 ^ v.to_bits() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) as usize) | 1,
		Pixels::U8(b) => b.key() ^ i.color_space as usize,
		// deep pixels are light already, only primaries of their own change them
		Pixels::F32(b) => b.key() ^ (i.color_space == r3d_core::ColorSpace::Acescg) as usize,
	}
}
/// Any picture as linear colour.
pub fn linear_pixels(i: &Image) -> (Vec<[f32; 4]>, usize, usize) {
	let (w, h) = (i.width.max(1) as usize, i.height.max(1) as usize);
	let mut px = match &i.pixels {
		Pixels::None => vec![i.generated_color.to_array(); w * h],
		Pixels::F32(b) => b.as_chunks::<4>().0.to_vec(),
		Pixels::U8(b) => {
			let lut: Vec<f32> = (0..256)
				.map(|v| {
					let v = v as f32 / 255.0;
					if i.color_space != r3d_core::ColorSpace::Srgb { v } else if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
				})
				.collect();
			b.as_chunks::<4>().0.iter().map(|c| [lut[c[0] as usize], lut[c[1] as usize], lut[c[2] as usize], c[3] as f32 / 255.0]).collect()
		}
	};
	if i.color_space == r3d_core::ColorSpace::Acescg && !matches!(i.pixels, Pixels::None) {
		px.par_iter_mut().for_each(|c| *c = r3d_nodes::tex::image::from_acescg(glam::Vec4::from_array(*c)).to_array());
	}
	(px, w, h)
}
impl Textures {
	fn new(gpu: &Gpu) -> Self {
		let s = |f: FilterMode| gpu.device.create_sampler(&SamplerDescriptor { address_mode_u: AddressMode::Repeat, address_mode_v: AddressMode::Repeat, mag_filter: f, min_filter: f, ..Default::default() });
		let blank = gpu.texture("blank", 1, 1, TextureFormat::Rgba8Unorm, TextureUsages::TEXTURE_BINDING, Some(&[255, 0, 255, 255])).create_view(&Default::default());
		Textures { slots: Vec::new(), map: Default::default(), epoch: 0, linear: s(FilterMode::Linear), near: s(FilterMode::Nearest), blank }
	}
	fn get(&mut self, gpu: &Gpu, doc: &Document, id: Id<Image>) -> Result<u32> {
		let Some(i) = doc.images.get(id) else { return Ok(u32::MAX) };
		Ok(self.load(gpu, i, id)?.unwrap_or(u32::MAX))
	}
	pub fn image(&mut self, gpu: &Gpu, i: &Image) -> Result<Option<u32>> {
		self.load(gpu, i, Id::NONE)
	}
	fn load(&mut self, gpu: &Gpu, i: &Image, id: Id<Image>) -> Result<Option<u32>> {
		let k = pixels_key(i);
		if let Some(t) = self.map.get(&k) {
			let s = &mut self.slots[*t as usize];
			if s.owner != id {
				s.owner = Id::NONE;
			}
			return Ok(Some(*t));
		}
		let old = self.slots.iter().position(|s| id != Id::NONE && s.owner == id);
		if let Some(n) = old {
			let s = &mut self.slots[n];
			let (w, h) = (i.width.max(1) as u32, i.height.max(1) as u32);
			if let (Pixels::U8(a), Pixels::U8(b)) = (&s.from, &i.pixels)
				&& (s.tex.width(), s.tex.height(), s.space) == (w, h, i.color_space)
				&& b.len() == (w * h * 4) as usize
				&& let Some(rects) = r3d_core::buf::painted_since(a.key(), b.key())
			{
				// painted on: only what is new goes to the card
				for [x, y, rw, rh] in rects {
					let to = wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x, y, z: 0 }, ..s.tex.as_image_copy() };
					gpu.queue.write_texture(to, b, wgpu::TexelCopyBufferLayout { offset: ((y * w + x) * 4) as u64, bytes_per_row: Some(w * 4), rows_per_image: None }, wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 });
				}
				s.from = i.pixels.clone();
				self.map.retain(|_, t| *t != n as u32);
				self.map.insert(k, n as u32);
				return Ok(Some(n as u32));
			}
		}
		let (mut w, mut h) = (i.width.max(1) as u32, i.height.max(1) as u32);
		let top = gpu.device.limits().max_texture_dimension_2d;
		if old.is_none() && self.slots.len() as u32 >= MAX_TEXTURES {
			bail!("more than {MAX_TEXTURES} pictures in one scene");
		}
		let t = match &i.pixels {
			Pixels::U8(b) if w <= top && h <= top && b.len() == (w * h * 4) as usize && i.color_space != r3d_core::ColorSpace::Acescg => {
				let f = if i.color_space == r3d_core::ColorSpace::Srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
				gpu.checked("picture", || gpu.texture(&i.name, w, h, f, TextureUsages::TEXTURE_BINDING, Some(b)))?
			}
			_ => {
				let (mut px, sw, sh) = linear_pixels(i);
				if px.len() != sw * sh {
					return Ok(None);
				}
				if matches!(i.pixels, Pixels::None) {
					px.truncate(1);
					(w, h) = (1, 1);
				}
				let half: Vec<half::f16> = px.par_iter().flat_map_iter(|c| c.map(|v| half::f16::from_f32(v.clamp(-65504.0, 65504.0)))).collect();
				gpu.checked("picture", || gpu.texture(&i.name, w.min(top), h.min(top), TextureFormat::Rgba16Float, TextureUsages::TEXTURE_BINDING, Some(bytemuck::cast_slice(&half))))?
			}
		};
		let slot = Slot { view: t.create_view(&Default::default()), tex: t, from: i.pixels.clone(), space: i.color_space, owner: id };
		let n = old.unwrap_or(self.slots.len());
		self.map.retain(|_, t| *t != n as u32);
		match self.slots.get_mut(n) {
			Some(s) => *s = slot,
			None => self.slots.push(slot),
		}
		self.map.insert(k, n as u32);
		self.epoch += 1;
		Ok(Some(n as u32))
	}
	pub fn len(&self) -> u32 {
		self.slots.len() as u32
	}
	pub fn is_empty(&self) -> bool {
		self.slots.is_empty()
	}
	/// All pictures for a binding array; never empty.
	pub fn all(&self) -> Vec<&TextureView> {
		if self.slots.is_empty() { vec![&self.blank] } else { self.slots.iter().map(|s| &s.view).collect() }
	}
}
