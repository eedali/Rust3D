//! The viewport picture: solid, wire and overlays, drawn from the same evaluated scene the path tracer uses. Every call
//! adds one slightly shifted picture, so a view that stands still becomes smooth within a few frames.
mod edit;
pub mod marks;
pub mod nav;
mod overlay;
pub mod store;

use crate::heap::Heap;
use crate::skin::{Skinner, Task};
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use edit::EditBuffers;
use glam::{Mat3, Mat4, Vec3, Vec4};
pub use marks::{Marks, register_marks};
pub use nav::Orbit;
pub use overlay::{Dot, Overlay, Segment, Tint, rgba};
use r3d_core::{CameraKind, DisplayType, Document, Grade, Id, Image, Lens, Mesh, Object, ViewTransform};
use r3d_eval::{EvalScene, Instance};
use r3d_gpu::wgpu::*;
use r3d_gpu::{Gpu, storage_ro, storage_rw, uniform_at};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;
use store::{Extra, Packed, Picture};

pub const SELECTED: u32 = 0x8000_0000;
pub const ACTIVE: u32 = 0x4000_0000;
const GHOSTED: u32 = 0x2000_0000;
const ID: u32 = 0x00ff_ffff;
/// Pictures that make up a finished view.
pub const SAMPLES: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum Paint {
	#[default]
	Material,
	Object,
	Random,
	Single,
	/// colour attribute of the mesh
	Vertex,
}
/// How a view looks. Colours are as shown on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
	pub wireframe: bool,
	/// 0 = studio light, 1 = flat, 2.. = matcaps
	pub light: u32,
	pub paint: Paint,
	pub single: Vec3,
	/// 1 = solid
	pub xray: f32,
	pub cavity: f32,
	/// contact shadow, 0 = off
	pub ao: f32,
	/// strength of the wires drawn over the surfaces, 0 = none
	pub wires: f32,
	pub outline: bool,
	pub face_orientation: bool,
	pub background: [Vec3; 2],
	pub select: Vec3,
	pub active: Vec3,
	/// size of a small grid cell; 0 = no grid
	pub grid: f32,
	/// axis across the grid: 0 = Z, 1 = Y, 2 = X
	pub plane: u32,
	/// an object whose hidden faces are left out: strength of its mask and of the colours of its face sets
	pub cover: Option<(Id<Object>, f32, f32)>,
	/// what surfaces with a material show instead of its colour
	pub pictures: Vec<(Id<r3d_core::Material>, Id<r3d_core::Image>)>,
	/// an object that shows a number per vertex, from blue (0) to red (1), instead of its colour
	pub heat: Option<(Id<Object>, String)>,
}
impl Default for Look {
	fn default() -> Self {
		Look {
			wireframe: false,
			light: 0,
			paint: Paint::Material,
			single: Vec3::splat(0.8),
			xray: 1.0,
			cavity: 0.5,
			ao: 0.0,
			wires: 0.0,
			outline: true,
			face_orientation: false,
			background: [Vec3::new(0.108, 0.122, 0.137), Vec3::new(0.060, 0.069, 0.079)],
			select: Vec3::new(0.20, 0.77, 0.64),
			active: Vec3::new(0.35, 0.957, 0.796),
			grid: 1.0,
			plane: 0,
			cover: None,
			pictures: Vec::new(),
			heat: None,
		}
	}
}

/// The mesh in edit mode, drawn over everything else.
#[derive(Clone)]
pub struct Editing {
	pub object: Id<Object>,
	pub mesh: Mesh,
	pub matrix: Mat4,
	/// 1 vertices, 2 edges, 4 faces, 8 all faces tinted; 16 seams, 32 sharp edges, 64 creases, 128 bevel weights look
	/// like any other edge
	pub show: u32,
	/// how far it may lie behind something and is still seen
	pub offset: f32,
}
/// A path traced picture under the overlays.
pub struct Film<'a> {
	pub sum: &'a Buffer,
	pub samples: u32,
	pub width: u32,
	pub height: u32,
	/// already averaged and cleaned: one entry per pixel instead of the three of the tracer
	pub clean: bool,
	/// changes with the picture
	pub seen: u64,
	/// view pixels per picture pixel
	pub scale: f32,
	pub grade: &'a Grade,
	pub transparent: bool,
}
pub struct Input<'a> {
	pub scene: &'a EvalScene,
	/// changes whenever the scene, the selection or `overlay` does
	pub stamp: u64,
	pub lens: Lens,
	pub size: (u32, u32),
	pub look: &'a Look,
	pub overlay: &'a Overlay,
	pub edit: Option<&'a Editing>,
	pub film: Option<Film<'a>>,
	/// objects not to draw
	pub hidden: &'a FxHashSet<Id<Object>>,
	pub behind: Option<Behind>,
}
/// A picture behind the scene, or over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Behind {
	pub image: Id<Image>,
	/// where the picture of the camera lies in the view: left, top, width, height, as shares of it
	pub rect: [f32; 4],
	pub alpha: f32,
	pub front: bool,
}
impl Behind {
	/// What the camera shows behind its scene.
	pub fn of(doc: &Document, camera: Id<Object>, rect: [f32; 4]) -> Option<Behind> {
		let c = doc.cameras.get(doc.objects.get(camera)?.data_id::<r3d_core::Camera>()?)?;
		(doc.images.get(c.background_image).is_some() && c.background_alpha > 0.0).then_some(Behind { image: c.background_image, rect, alpha: c.background_alpha.min(1.0), front: c.background_front })
	}
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq)]
struct Frame {
	vp: [[f32; 4]; 4],
	inv: [[f32; 4]; 4],
	view: [[f32; 4]; 4],
	eye: [f32; 4],
	res: [f32; 2],
	sample: u32,
	flags: u32,
	bg_a: [f32; 4],
	bg_b: [f32; 4],
	select: [f32; 4],
	active: [f32; 4],
	single: [f32; 4],
	xray: f32,
	wire: f32,
	light: u32,
	cavity: f32,
	grid: f32,
	grid_fade: f32,
	film_n: f32,
	exposure: f32,
	tone: [f32; 4],
	view_kind: u32,
	film_w: u32,
	ao: f32,
	plane: u32,
	/// a picture behind the scene: where it lies in pixels; its place on the card
	back_at: [f32; 4],
	back: [u32; 4],
	/// how much of it is seen, 1 = over the scene
	back_k: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Item {
	model: [[f32; 4]; 4],
	normal: [[f32; 4]; 3],
	color: [f32; 4],
	idx: u32,
	pos: u32,
	nrm: u32,
	slots: u32,
	mats: u32,
	slot_count: u32,
	id: u32,
	edges: u32,
	color_attr: u32,
	/// 1 = normals per vertex, 2 = colours per vertex
	flags: u32,
	mask: u32,
	cover: u32,
	uv: u32,
	mask_k: f32,
	cover_k: f32,
	pad: u32,
}

/// vertices, instances, first instance
type Draw = (u32, u32, u32);

/// One viewport: its pictures and how far they have come.
pub struct View {
	size: (u32, u32),
	color: TextureView,
	normal: TextureView,
	id: TextureView,
	depth: TextureView,
	/// the depth itself, and a copy into which edges and vertices are drawn too when they are picked
	depths: [Texture; 2],
	pick_depth: TextureView,
	lit: TextureView,
	sum: TextureView,
	pick: TextureView,
	pub output: Texture,
	/// what the interface shows
	pub shown: TextureView,
	items: Buffer,
	mats: Buffer,
	lines: [Buffer; 6],
	counts: [u32; 6],
	solid: Vec<Draw>,
	wires: Vec<Draw>,
	made_for: Option<(u64, Look)>,
	last: Option<(Frame, u64, (usize, u32))>,
	frame: Option<(Frame, Mat4)>,
	samples: u32,
	film_seen: u64,
	edit: Option<EditBuffers>,
	/// replaced pictures need registering anew
	pub epoch: u32,
}
impl View {
	pub fn finished(&self) -> bool {
		self.samples >= SAMPLES
	}
	pub fn size(&self) -> (u32, u32) {
		self.size
	}
}

/// What lies under some pixels of a view.
#[derive(Clone, Debug, Default)]
pub struct Probe {
	pub x: u32,
	pub y: u32,
	pub w: u32,
	pub h: u32,
	/// object, or element of the edited mesh plus one; 0 = nothing
	pub ids: Vec<u32>,
	/// place in the world, meaningless where nothing was hit
	pub points: Vec<Vec3>,
	pub normals: Vec<Vec3>,
}
impl Probe {
	/// The hit nearest to the middle: pixel index.
	pub fn nearest(&self) -> Option<usize> {
		let (cx, cy) = ((self.w / 2) as i32, (self.h / 2) as i32);
		(0..self.ids.len()).filter(|i| self.ids[*i] != 0).min_by_key(|&i| {
			let (x, y) = (i as i32 % self.w as i32 - cx, i as i32 / self.w as i32 - cy);
			x * x + y * y
		})
	}
}

pub struct Renderer {
	pub gpu: Arc<Gpu>,
	heap: Heap,
	meshes: FxHashMap<u64, Packed>,
	/// (mesh, kind): 0 edges, 1 mask, 2 face sets, 3 texture coordinates, else a colour attribute
	extra: FxHashMap<(u64, u64), Extra>,
	pictures: FxHashMap<u32, Picture>,
	skinner: Skinner,
	/// meshes the card has to move before the next picture
	tasks: Vec<Task>,
	/// words sent to the card so far
	pub sent: u64,
	tick: u64,
	l_frame: BindGroupLayout,
	l_light: BindGroupLayout,
	l_marks: BindGroupLayout,
	l_edit: BindGroupLayout,
	l_add: BindGroupLayout,
	l_probe: BindGroupLayout,
	surface: RenderPipeline,
	light: RenderPipeline,
	wire: [RenderPipeline; 2],
	/// tint, line, dot; then the same in front of everything
	marks: [RenderPipeline; 6],
	/// face, edge, vertex; then the same seen through surfaces
	edits: [RenderPipeline; 6],
	picks: [RenderPipeline; 3],
	add: RenderPipeline,
	show: RenderPipeline,
	probe: ComputePipeline,
	nothing: Buffer,
	/// the way from light to the screen as a cube, for views without a formula in the shader, and what it was made from
	tone: Option<(Grade, Buffer)>,
}

/// Number of the response in the shader; 7 looks it up in a table.
pub fn view_kind(g: &Grade) -> u32 {
	let own = g.look != r3d_core::GradeLook::None || g.display != r3d_core::DisplaySpace::Srgb || !g.lut.is_empty() || g.white_balance;
	match g.view {
		_ if own => 7,
		ViewTransform::Film => 1,
		ViewTransform::Aces => 2,
		ViewTransform::Standard => 5,
		ViewTransform::Raw => 6,
		_ => 7,
	}
}

const F_COLOR: TextureFormat = TextureFormat::Rgba8UnormSrgb;
const F_NORMAL: TextureFormat = TextureFormat::Rgba16Float;
const F_ID: TextureFormat = TextureFormat::R32Uint;
const F_DEPTH: TextureFormat = TextureFormat::Depth32Float;
const F_LIT: TextureFormat = TextureFormat::Rgba16Float;
const F_OUT: TextureFormat = TextureFormat::Rgba8Unorm;

const PROBE: &str = "
struct P { x: u32, y: u32, w: u32, h: u32, inv: mat4x4f, view: mat4x4f, res: vec4f }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var g_id: texture_2d<u32>;
@group(0) @binding(2) var g_depth: texture_depth_2d;
@group(0) @binding(3) var g_normal: texture_2d<f32>;
@group(0) @binding(4) var<storage, read_write> out: array<vec4f>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) g: vec3u) {
	if (g.x >= p.w || g.y >= p.h) { return; }
	let q = vec2i(vec2u(p.x, p.y) + g.xy);
	let i = (g.y * p.w + g.x) * 2u;
	let z = textureLoad(g_depth, q, 0);
	let h = p.inv * vec4f((f32(q.x) + .5) / p.res.x * 2. - 1., 1. - (f32(q.y) + .5) / p.res.y * 2., z, 1.);
	let n = textureLoad(g_normal, q, 0).xyz;
	out[i] = vec4f(h.xyz / h.w, bitcast<f32>(textureLoad(g_id, q, 0).r));
	out[i + 1u] = vec4f(transpose(mat3x3f(p.view[0].xyz, p.view[1].xyz, p.view[2].xyz)) * n, z);
}";

struct Pipe<'a> {
	vs: &'a str,
	fs: &'a str,
	layouts: &'a [&'a BindGroupLayout],
	targets: &'a [(TextureFormat, Option<BlendState>)],
	/// write depth, comparison
	depth: Option<(bool, CompareFunction)>,
}

impl Renderer {
	pub fn new(gpu: Arc<Gpu>) -> Result<Renderer> {
		let g = &*gpu;
		let both = ShaderStages::VERTEX_FRAGMENT;
		let tex = |sample_type| BindingType::Texture { sample_type, view_dimension: TextureViewDimension::D2, multisampled: false };
		let (float, uint, depth) = (tex(TextureSampleType::Float { filterable: false }), tex(TextureSampleType::Uint), tex(TextureSampleType::Depth));
		let l_frame = g.layout("view", both, &[uniform_at(false), storage_ro(), storage_ro(), storage_ro()]);
		let l_light = g.layout("light", ShaderStages::FRAGMENT, &[float, float, uint, depth, storage_ro(), storage_ro()]);
		let l_marks = g.layout("marks", ShaderStages::VERTEX, &[storage_ro(), storage_ro(), storage_ro()]);
		let l_edit = g.layout("edit", both, &[uniform_at(false), storage_ro(), storage_ro(), storage_ro(), storage_ro()]);
		let l_add = g.layout("add", ShaderStages::FRAGMENT, &[float]);
		let l_probe = g.layout("probe", ShaderStages::COMPUTE, &[uniform_at(false), uint, depth, float, storage_rw()]);
		let module = g.shader("view", &(include_str!("view.wgsl").to_string() + &crate::color::view::wgsl()))?;
		let over = Some(BlendState::ALPHA_BLENDING);
		let plus = Some(BlendState { color: BlendComponent { src_factor: BlendFactor::One, dst_factor: BlendFactor::One, operation: BlendOperation::Add }, alpha: BlendComponent { src_factor: BlendFactor::One, dst_factor: BlendFactor::One, operation: BlendOperation::Add } });
		let list = [
			Pipe { vs: "surface_vs", fs: "surface_fs", layouts: &[&l_frame], targets: &[(F_COLOR, None), (F_NORMAL, None), (F_ID, None)], depth: Some((true, CompareFunction::Greater)) },
			Pipe { vs: "full_vs", fs: "light_fs", layouts: &[&l_frame, &l_light], targets: &[(F_LIT, None)], depth: None },
			Pipe { vs: "wire_vs", fs: "mark_fs", layouts: &[&l_frame], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "wire_vs", fs: "mark_fs", layouts: &[&l_frame], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "tint_vs", fs: "flat_fs", layouts: &[&l_frame, &l_marks], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "line_vs", fs: "mark_fs", layouts: &[&l_frame, &l_marks], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "dot_vs", fs: "mark_fs", layouts: &[&l_frame, &l_marks], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "tint_vs", fs: "flat_fs", layouts: &[&l_frame, &l_marks], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "line_vs", fs: "mark_fs", layouts: &[&l_frame, &l_marks], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "dot_vs", fs: "mark_fs", layouts: &[&l_frame, &l_marks], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "eface_vs", fs: "flat_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "eedge_vs", fs: "mark_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "evert_vs", fs: "mark_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "eface_vs", fs: "flat_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "eedge_vs", fs: "mark_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "evert_vs", fs: "mark_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_LIT, over)], depth: Some((false, CompareFunction::Always)) },
			Pipe { vs: "eface_vs", fs: "pick_face_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_ID, None)], depth: Some((false, CompareFunction::GreaterEqual)) },
			Pipe { vs: "pick_edge_vs", fs: "pick_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_ID, None)], depth: Some((true, CompareFunction::GreaterEqual)) },
			Pipe { vs: "pick_vert_vs", fs: "pick_fs", layouts: &[&l_frame, &l_edit], targets: &[(F_ID, None)], depth: Some((true, CompareFunction::GreaterEqual)) },
			Pipe { vs: "full_vs", fs: "add_fs", layouts: &[&l_frame, &l_add], targets: &[(F_LIT, plus)], depth: None },
			Pipe { vs: "full_vs", fs: "show_fs", layouts: &[&l_frame, &l_add], targets: &[(F_OUT, None)], depth: None },
		];
		let mut made: Vec<RenderPipeline> = list.par_iter().map(|p| pipeline(g, &module, p)).collect::<Result<_>>()?;
		let mut take = |n: usize| made.drain(..n).collect::<Vec<_>>();
		let surface = take(1).remove(0);
		let light = take(1).remove(0);
		let wire = take(2).try_into().unwrap();
		let marks = take(6).try_into().unwrap();
		let edits = take(6).try_into().unwrap();
		let picks = take(3).try_into().unwrap();
		let add = take(1).remove(0);
		let show = take(1).remove(0);
		let probe = g.compute("probe", &g.shader("probe", PROBE)?, "main", &[&l_probe])?;
		let nothing = g.buffer("nothing", 64, BufferUsages::STORAGE | BufferUsages::COPY_DST);
		Ok(Renderer { heap: Heap::new(g, 6 << 18), meshes: Default::default(), extra: Default::default(), pictures: Default::default(), skinner: Skinner::new(&gpu)?, tasks: Vec::new(), sent: 0, tick: 0, l_frame, l_light, l_marks, l_edit, l_add, l_probe, surface, light, wire, marks, edits, picks, add, show, probe, nothing, tone: None, gpu })
	}

	pub fn view(&self, size: (u32, u32)) -> View {
		let g = &*self.gpu;
		let (w, h) = (size.0.max(1), size.1.max(1));
		let t = |name: &str, f, extra: TextureUsages| g.texture(name, w, h, f, TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | extra, None);
		let v = |name: &str, f| t(name, f, TextureUsages::empty()).create_view(&Default::default());
		let output = t("view", F_OUT, TextureUsages::COPY_SRC);
		let depths = [t("view depth", F_DEPTH, TextureUsages::COPY_SRC), t("pick depth", F_DEPTH, TextureUsages::COPY_DST)];
		let b = || g.buffer("view data", 16, BufferUsages::STORAGE | BufferUsages::COPY_DST);
		View {
			size: (w, h),
			color: v("view colour", F_COLOR),
			normal: v("view normal", F_NORMAL),
			id: v("view id", F_ID),
			depth: depths[0].create_view(&Default::default()),
			pick_depth: depths[1].create_view(&Default::default()),
			depths,
			lit: v("view light", F_LIT),
			sum: v("view sum", F_LIT),
			pick: v("view pick", F_ID),
			shown: output.create_view(&Default::default()),
			output,
			items: b(),
			mats: b(),
			lines: std::array::from_fn(|_| b()),
			counts: [0; 6],
			solid: Vec::new(),
			wires: Vec::new(),
			made_for: None,
			last: None,
			frame: None,
			samples: 0,
			film_seen: 0,
			edit: None,
			epoch: 0,
		}
	}
	/// Give a view another size; it starts anew.
	pub fn resize(&self, v: &mut View, size: (u32, u32)) {
		if v.size != (size.0.max(1), size.1.max(1)) {
			let epoch = v.epoch + 1;
			*v = self.view(size);
			v.epoch = epoch;
		}
	}

	/// Forget meshes nobody has drawn for a while.
	fn clean(&mut self) {
		if self.tick.is_multiple_of(60) {
			self.forget(240);
		}
	}
	fn forget(&mut self, age: u64) {
		let old = self.tick.saturating_sub(age);
		let heap = &mut self.heap;
		self.meshes.retain(|_, p| {
			if p.used < old {
				heap.release(p.block());
			}
			p.used >= old
		});
		self.extra.retain(|_, e| {
			if e.used < old {
				heap.release(e.block);
			}
			e.used >= old
		});
		self.pictures.retain(|_, e| {
			if e.used < old {
				heap.release(e.block);
			}
			e.used >= old
		});
	}

	fn scene(&mut self, v: &mut View, i: &Input) -> Result<()> {
		self.tick += 1;
		self.clean();
		let doc = &i.scene.doc;
		let active = doc.active();
		let look = i.look;
		let mut list: Vec<&Instance> = i.scene.instances.iter().filter(|x| !i.hidden.contains(&x.object) && !i.hidden.contains(&x.root)).collect();
		// copies of one mesh next to each other become one draw call
		list.sort_by_key(|x| (x.mesh.key, x.object.idx));
		let mut mats: Vec<[f32; 4]> = Vec::new();
		let mut want: Vec<(usize, Id<r3d_core::Image>)> = Vec::new();
		let mut known: FxHashMap<(Vec<Option<Id<r3d_core::Material>>>, u32), (u32, u32)> = FxHashMap::default();
		let mut items: Vec<Item> = Vec::with_capacity(list.len());
		(v.solid, v.wires) = (Vec::new(), Vec::new());
		let mut last = (0, false, false);
		let busy: FxHashSet<u64> = list.iter().map(|x| x.mesh.key).collect();
		for x in &list {
			let Some(o) = doc.objects.get(x.object) else { continue };
			let root = doc.objects.get(x.root).unwrap_or(o);
			let m = &x.mesh;
			let (idx, pos, nrm, slots, soft) = self.upload(m, &busy)?;
			let mut flags = soft as u32;
			let ghost = o.opacity < 0.999;
			let heat = look.heat.as_ref().filter(|h| h.0 == x.object).map(|h| &h.1);
			// drawings bring their own colours, and as ink they take no light
			let ink = o.data_id::<r3d_core::Drawing>().and_then(|d| doc.drawings.get(d)).filter(|_| heat.is_none()).map(|d| d.shading == r3d_core::DrawingShading::Ink);
			let per_object = match look.paint {
				_ if heat.is_some() => (x.object.idx + 1) | 1 << 30,
				_ if ink.is_some() => (x.object.idx + 1) | 1 << 29,
				Paint::Material | Paint::Vertex => 0,
				Paint::Object | Paint::Random => x.object.idx + 1,
				Paint::Single => 0,
			};
			let (at, n) = *known.entry((x.materials.clone(), per_object | ((ghost as u32) << 31))).or_insert_with(|| {
				let at = mats.len() as u32;
				for s in x.materials.iter() {
					let shown = s.filter(|_| heat.is_none()).and_then(|s| look.pictures.iter().find(|p| p.0 == s)).map(|p| p.1);
					let mat = s.and_then(|s| doc.materials.get(s));
					let mut c = mat.map_or(Vec4::new(0.8, 0.8, 0.8, 1.0), |m| m.viewport_color);
					let (metal, rough) = mat.map_or((0.0, 0.5), |m| (m.viewport_metallic, m.viewport_roughness));
					match look.paint {
						_ if heat.is_some() || ink.is_some() => c = Vec4::ONE,
						Paint::Material => {}
						Paint::Object => c = o.color,
						Paint::Random => c = hue(x.random).extend(1.0),
						Paint::Single => c = look.single.extend(1.0),
						Paint::Vertex => c = Vec4::ONE,
					}
					let a = c.w * o.opacity;
					if shown.is_some() {
						c = Vec4::ONE.with_w(c.w);
					}
					mats.push(c.to_array());
					mats.push([metal, rough, a, match ink { None => 0.0, Some(false) => 1.0, Some(true) => 2.0 }]);
					mats.push([0.0; 4]);
					if let Some(id) = shown {
						want.push((mats.len() - 1, id));
					}
				}
				(at, x.materials.len() as u32)
			});
			let mut color_attr = 0;
			let colors = if let Some(name) = heat {
				// without weights everything is cold
				if m.attr(name).is_none() {
					let k = mats.len();
					mats[k - 3..k - 2].iter_mut().for_each(|c| *c = warmth(0.0).to_array());
				}
				self.colors(m, name, "heat", |w| pack(warmth(w.x)))?
			} else if ink.is_some() {
				// eight bits are enough for the dark ones when they hold the square root
				self.colors(m, r3d_core::attr::COLOR, "ink", |c| pack(c.truncate().max(Vec3::ZERO).map(f32::sqrt).extend(c.w)))?
			} else if look.paint == Paint::Vertex {
				let name = m.src.active_color.clone();
				self.colors(m, &name, "color", pack)?
			} else {
				(0, false)
			};
			if colors.0 != 0 {
				color_attr = colors.0;
				flags |= (colors.1 as u32) << 1;
			}
			let (mut mask, mut cover, mut ks) = (0, 0, (0.0, 0.0));
			if let Some((_, a, b)) = look.cover.filter(|c| c.0 == x.object) {
				mask = if a > 0.0 { self.mask(m)? } else { 0 };
				cover = self.cover(m, b > 0.0)?;
				ks = (a, b);
			}
			let uv = if look.pictures.is_empty() { 0 } else { self.uvs(m)? };
			let wire = look.wireframe || look.wires > 0.0 || o.show_wire || matches!(o.display_type, DisplayType::Wire) || x.volume.is_some();
			let edges = if wire { self.edges(m)? } else { 0 };
			let solid = !look.wireframe && !matches!(o.display_type, DisplayType::Wire | DisplayType::Bounds) && x.volume.is_none();
			let normal = Mat3::from_mat4(x.matrix).inverse().transpose();
			let mut id = (x.root.idx + 1) & ID;
			if root.selected {
				id |= SELECTED;
			}
			if active == Some(x.root) {
				id |= ACTIVE;
			}
			if ghost {
				id |= GHOSTED;
			}
			items.push(Item {
				model: x.matrix.to_cols_array_2d(),
				normal: normal.to_cols_array_2d().map(|c| [c[0], c[1], c[2], 0.0]),
				color: o.color.to_array(),
				idx,
				pos,
				nrm,
				slots,
				mats: at,
				slot_count: n.max(1),
				id,
				edges,
				color_attr,
				flags,
				mask,
				cover,
				uv,
				mask_k: ks.0,
				cover_k: ks.1,
				pad: 0,
			});
			let k = items.len() as u32 - 1;
			let same = last == (m.key, solid, edges != 0);
			let add = |l: &mut Vec<Draw>, n: u32| match l.last_mut().filter(|d| same && d.2 + d.1 == k) {
				Some(d) => d.1 += 1,
				None => l.push((n, 1, k)),
			};
			if solid {
				add(&mut v.solid, m.indices.len() as u32 * 3);
			}
			if edges != 0 {
				add(&mut v.wires, m.src.edges.len() as u32 * 6);
			}
			last = (m.key, solid, edges != 0);
		}
		for (at, id) in want {
			if let Some(p) = doc.images.get(id).map(|i| self.picture(id, i)).transpose()?.flatten() {
				mats[at] = p.map(f32::from_bits);
			}
		}
		if mats.is_empty() {
			mats.push([0.8; 4]);
			mats.push([0.0; 4]);
			mats.push([0.0; 4]);
		}
		fill(&self.gpu, &mut v.items, &items);
		fill(&self.gpu, &mut v.mats, &mats);
		let o = i.overlay;
		fill(&self.gpu, &mut v.lines[0], &o.lines);
		fill(&self.gpu, &mut v.lines[1], &o.dots);
		fill(&self.gpu, &mut v.lines[2], &o.tints);
		fill(&self.gpu, &mut v.lines[3], &o.front_lines);
		fill(&self.gpu, &mut v.lines[4], &o.front_dots);
		fill(&self.gpu, &mut v.lines[5], &o.front_tints);
		v.counts = [o.tints.len() as u32, o.lines.len() as u32 * 6, o.dots.len() as u32 * 6, o.front_tints.len() as u32, o.front_lines.len() as u32 * 6, o.front_dots.len() as u32 * 6];
		Ok(())
	}

	/// Add one picture to the view. True while more would make it better.
	pub fn draw(&mut self, v: &mut View, i: &Input) -> Result<bool> {
		self.resize(v, i.size);
		let aspect = v.size.0 as f32 / v.size.1 as f32;
		let (view, proj) = (i.lens.view(), i.lens.projection(aspect));
		let look = i.look;
		let g = i.film.as_ref();
		let grade = g.map(|f| f.grade);
		let film = grade.is_some_and(|g| g.view == ViewTransform::Film);
		let mut back = ([0.0; 4], [0; 4], [0.0; 4]);
		if let Some(b) = i.behind
			&& let Some(m) = i.scene.doc.images.get(b.image)
			&& let Some(p) = self.picture(b.image, m)?
		{
			// whole, in the middle of the frame
			let (fw, fh) = (b.rect[2] * v.size.0 as f32, b.rect[3] * v.size.1 as f32);
			let k = (fw / p[1] as f32).min(fh / p[2] as f32);
			let (w, h) = (p[1] as f32 * k, p[2] as f32 * k);
			back = ([b.rect[0] * v.size.0 as f32 + (fw - w) * 0.5, b.rect[1] * v.size.1 as f32 + (fh - h) * 0.5, w, h], p, [b.alpha, b.front as u32 as f32, 1.0 / k, 0.0]);
		}
		let frame = Frame {
			vp: (proj * view).to_cols_array_2d(),
			inv: (proj * view).inverse().to_cols_array_2d(),
			view: view.to_cols_array_2d(),
			eye: i.lens.position().extend((i.lens.kind != CameraKind::Orthographic) as u32 as f32).to_array(),
			res: [v.size.0 as f32, v.size.1 as f32],
			sample: 0,
			flags: look.wireframe as u32 | (look.face_orientation as u32) << 1 | (look.outline as u32) << 2 | (g.is_some_and(|f| f.transparent) as u32) << 4 | (g.is_some_and(|f| f.clean) as u32) << 5,
			bg_a: look.background[0].extend(1.0).to_array(),
			bg_b: look.background[1].extend(1.0).to_array(),
			select: look.select.extend(1.0).to_array(),
			active: look.active.extend(1.0).to_array(),
			single: look.single.extend(g.map_or(1.0, |f| f.scale)).to_array(),
			xray: look.xray,
			wire: if look.wireframe { 0.9 } else { look.wires },
			light: look.light,
			cavity: look.cavity,
			grid: look.grid,
			grid_fade: if g.is_some() { 0.6 } else { 1.0 },
			film_n: 0.0,
			exposure: grade.map_or(1.0, |g| (g.exposure + g.iris).exp2()),
			tone: grade.map_or([1.0; 4], |g| if film { [g.slope, g.power, g.saturation, 1.0 / g.gamma.max(0.01)] } else { [1.0, 1.0, 1.0, 1.0 / g.gamma.max(0.01)] }),
			view_kind: grade.map_or(0, view_kind),
			film_w: g.map_or(0, |f| if f.clean { f.width | f.height << 16 } else { f.width }),
			ao: look.ao,
			plane: look.plane,
			back_at: back.0,
			back: back.1,
			back_k: back.2,
		};
		let edit_key = i.edit.map_or((0, 0), |e| (e.mesh.positions.key(), e.show));
		if v.made_for.as_ref().is_none_or(|m| m.0 != i.stamp || m.1 != *look) {
			let r = self.scene(v, i);
			self.skinner.run(&self.gpu, &self.heap.buf, &std::mem::take(&mut self.tasks))?;
			r?;
			v.made_for = Some((i.stamp, look.clone()));
			v.samples = 0;
			v.last = None;
		}
		if v.last.as_ref().is_none_or(|l| *l != (frame, i.stamp, edit_key)) {
			v.samples = 0;
			v.last = Some((frame, i.stamp, edit_key));
		}
		match i.edit {
			Some(e) => {
				if v.edit.as_ref().is_none_or(|b| !b.fits(e)) {
					v.edit = Some(EditBuffers::new(&self.gpu, e, v.edit.take()));
				}
				v.edit.as_ref().unwrap().place(&self.gpu, e);
			}
			None => v.edit = None,
		}
		let film_n = g.map_or(0, |f| f.samples);
		let film_seen = g.map_or(0, |f| f.seen);
		if film_seen != v.film_seen {
			// the traced picture got better: put the overlays over the new one
			v.film_seen = film_seen;
			v.samples = v.samples.min(SAMPLES - 1);
			if film_n > 0 {
				v.samples = 0;
			}
		}
		if v.samples >= SAMPLES {
			return Ok(false);
		}
		// ---- this picture, shifted by a part of a pixel
		let k = v.samples;
		let j = if k == 0 { (0.0, 0.0) } else { (halton(k, 2) - 0.5, halton(k, 3) - 0.5) };
		let shift = Mat4::from_translation(Vec3::new(2.0 * j.0 / v.size.0 as f32, 2.0 * j.1 / v.size.1 as f32, 0.0));
		let vp = shift * proj * view;
		let f = Frame { vp: vp.to_cols_array_2d(), inv: vp.inverse().to_cols_array_2d(), sample: k, film_n: film_n as f32, ..frame };
		v.frame = Some((f, view));
		let gpu = self.gpu.clone();
		let u = gpu.uniform("view", &f);
		let base = gpu.bind("view", &self.l_frame, &[u.as_entire_binding(), self.heap.buf.as_entire_binding(), v.items.as_entire_binding(), v.mats.as_entire_binding()]);
		let film_buf = g.map_or(&self.nothing, |f| f.sum);
		if let Some(g) = grade.filter(|g| view_kind(g) == 7) {
			// exposure is not in the table
			let g = Grade { exposure: 0.0, iris: 0.0, ..g.clone() };
			if self.tone.as_ref().is_none_or(|t| t.0 != g) {
				let b = gpu.storage("tone", &crate::color::view::table(&g));
				self.tone = Some((g, b));
			}
		}
		let tone = self.tone.as_ref().map_or(&self.nothing, |t| &t.1);
		let light = gpu.bind("light", &self.l_light, &[tv(&v.color), tv(&v.normal), tv(&v.id), tv(&v.depth), film_buf.as_entire_binding(), tone.as_entire_binding()]);
		let mut e = gpu.encoder("view");
		{
			let mut p = e.begin_render_pass(&RenderPassDescriptor {
				label: Some("surfaces"),
				color_attachments: &[target(&v.color, Some(Color::TRANSPARENT)), target(&v.normal, Some(Color::TRANSPARENT)), target(&v.id, Some(Color::TRANSPARENT))],
				depth_stencil_attachment: Some(depth(&v.depth, true)),
				..Default::default()
			});
			p.set_pipeline(&self.surface);
			p.set_bind_group(0, &base, &[]);
			for d in &v.solid {
				p.draw(0..d.0, d.2..d.2 + d.1);
			}
		}
		{
			let mut p = e.begin_render_pass(&RenderPassDescriptor { label: Some("light"), color_attachments: &[target(&v.lit, Some(Color::BLACK))], ..Default::default() });
			p.set_pipeline(&self.light);
			p.set_bind_group(0, &base, &[]);
			p.set_bind_group(1, &light, &[]);
			p.draw(0..3, 0..1);
		}
		{
			let near = gpu.bind("marks", &self.l_marks, &[v.lines[0].as_entire_binding(), v.lines[1].as_entire_binding(), v.lines[2].as_entire_binding()]);
			let front = gpu.bind("marks", &self.l_marks, &[v.lines[3].as_entire_binding(), v.lines[4].as_entire_binding(), v.lines[5].as_entire_binding()]);
			let mut p = e.begin_render_pass(&RenderPassDescriptor { label: Some("overlays"), color_attachments: &[target(&v.lit, None)], depth_stencil_attachment: Some(depth(&v.depth, false)), ..Default::default() });
			p.set_bind_group(0, &base, &[]);
			let through = look.xray < 1.0 || look.wireframe;
			if !v.wires.is_empty() {
				p.set_pipeline(&self.wire[look.wireframe as usize]);
				for d in &v.wires {
					p.draw(0..d.0, d.2..d.2 + d.1);
				}
			}
			for (n, pipe) in self.marks[..3].iter().enumerate() {
				if v.counts[n] > 0 {
					p.set_pipeline(pipe);
					p.set_bind_group(1, &near, &[]);
					p.draw(0..v.counts[n], 0..1);
				}
			}
			if let Some(b) = &v.edit {
				let g = b.bind(&gpu, &self.l_edit);
				p.set_bind_group(1, &g, &[]);
				for (n, c) in b.counts().into_iter().enumerate() {
					if c > 0 && (n != 2 || b.show & 1 != 0) {
						p.set_pipeline(&self.edits[n + if through { 3 } else { 0 }]);
						p.draw(0..c, 0..1);
					}
				}
			}
			for (n, pipe) in self.marks[3..].iter().enumerate() {
				if v.counts[n + 3] > 0 {
					p.set_pipeline(pipe);
					p.set_bind_group(1, &front, &[]);
					p.draw(0..v.counts[n + 3], 0..1);
				}
			}
		}
		for (src, dst, pipe, clear) in [(&v.lit, &v.sum, &self.add, (k == 0).then_some(Color::TRANSPARENT)), (&v.sum, &v.shown, &self.show, Some(Color::BLACK))] {
			let g = gpu.bind("add", &self.l_add, &[tv(src)]);
			let mut p = e.begin_render_pass(&RenderPassDescriptor { label: Some("add"), color_attachments: &[target(dst, clear)], ..Default::default() });
			p.set_pipeline(pipe);
			p.set_bind_group(0, &base, &[]);
			p.set_bind_group(1, &g, &[]);
			p.draw(0..3, 0..1);
		}
		gpu.submit(e);
		v.samples += 1;
		Ok(v.samples < SAMPLES)
	}
	/// Until it cannot get better, for pictures nobody watches being made.
	pub fn draw_all(&mut self, v: &mut View, i: &Input) -> Result<()> {
		while self.draw(v, i)? {}
		Ok(())
	}

	/// What lies under a rectangle of pixels in the picture drawn last. With `elements`, the numbers are vertices, edges
	/// or faces (1, 2, 4) of the edited mesh; see [`Renderer::element`].
	pub fn probe(&self, v: &View, x: i64, y: i64, w: u32, h: u32, elements: u32) -> Result<Probe> {
		let (vw, vh) = (v.size.0 as i64, v.size.1 as i64);
		let (x0, y0) = (x.clamp(0, vw), y.clamp(0, vh));
		let (x1, y1) = ((x + w as i64).clamp(x0, vw), (y + h as i64).clamp(y0, vh));
		let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
		let mut out = Probe { x: x0 as u32, y: y0 as u32, w, h, ..Default::default() };
		let Some((f, view)) = v.frame.filter(|_| w * h > 0) else { return Ok(out) };
		let gpu = &*self.gpu;
		let mut e = gpu.encoder("probe");
		if elements != 0
			&& let Some(b) = &v.edit
		{
			let u = gpu.uniform("view", &f);
			let base = gpu.bind("view", &self.l_frame, &[u.as_entire_binding(), self.heap.buf.as_entire_binding(), v.items.as_entire_binding(), v.mats.as_entire_binding()]);
			let g = b.bind(gpu, &self.l_edit);
			// of parts that lie behind each other beside the surface the nearer one counts
			e.copy_texture_to_texture(v.depths[0].as_image_copy(), v.depths[1].as_image_copy(), v.depths[0].size());
			let near = RenderPassDepthStencilAttachment { view: &v.pick_depth, depth_ops: Some(Operations { load: LoadOp::Load, store: StoreOp::Store }), stencil_ops: None };
			let mut p = e.begin_render_pass(&RenderPassDescriptor { label: Some("pick"), color_attachments: &[target(&v.pick, Some(Color::TRANSPARENT))], depth_stencil_attachment: Some(near), ..Default::default() });
			p.set_scissor_rect(x0 as u32, y0 as u32, w, h);
			p.set_bind_group(0, &base, &[]);
			p.set_bind_group(1, &g, &[]);
			for (bit, n) in [(4, 0), (2, 1), (1, 2)] {
				if elements & bit != 0 && b.counts()[n] > 0 {
					p.set_pipeline(&self.picks[n]);
					p.draw(0..b.counts()[n], 0..1);
				}
			}
		}
		#[repr(C)]
		#[derive(Clone, Copy, Pod, Zeroable)]
		struct P {
			rect: [u32; 4],
			inv: [[f32; 4]; 4],
			view: [[f32; 4]; 4],
			res: [f32; 4],
		}
		let u = gpu.uniform("probe", &P { rect: [x0 as u32, y0 as u32, w, h], inv: f.inv, view: view.to_cols_array_2d(), res: [f.res[0], f.res[1], 0.0, 0.0] });
		let bytes = w as u64 * h as u64 * 32;
		let buf = gpu.buffer("probe", bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
		let g = gpu.bind("probe", &self.l_probe, &[u.as_entire_binding(), tv(if elements != 0 && v.edit.is_some() { &v.pick } else { &v.id }), tv(&v.depth), tv(&v.normal), buf.as_entire_binding()]);
		{
			let mut p = e.begin_compute_pass(&Default::default());
			p.set_pipeline(&self.probe);
			p.set_bind_group(0, &g, &[]);
			p.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
		}
		gpu.submit(e);
		let d: Vec<[f32; 4]> = gpu.read(&buf, 0, bytes)?;
		for c in d.as_chunks::<2>().0 {
			let id = c[0][3].to_bits();
			out.ids.push(if elements != 0 { id } else { id & ID });
			out.points.push(Vec3::from_slice(&c[0]));
			out.normals.push(Vec3::from_slice(&c[1]));
		}
		Ok(out)
	}
	/// Turn a number from [`Renderer::probe`] into a kind (1 vertex, 2 edge, 4 face) and an index.
	pub fn element(v: &View, id: u32) -> Option<(u32, u32)> {
		v.edit.as_ref()?.element(id)
	}
	/// The picture as it is shown, 8 bits per channel with alpha.
	pub fn image(&self, v: &View) -> Result<Vec<u8>> {
		self.gpu.read_texture(&v.output)
	}
}

fn pipeline(g: &Gpu, module: &ShaderModule, p: &Pipe) -> Result<RenderPipeline> {
	g.checked(p.vs, || {
		let l: Vec<_> = p.layouts.iter().map(|l| Some(*l)).collect();
		let layout = g.device.create_pipeline_layout(&PipelineLayoutDescriptor { label: Some(p.vs), bind_group_layouts: &l, immediate_size: 0 });
		let targets: Vec<_> = p.targets.iter().map(|t| Some(ColorTargetState { format: t.0, blend: t.1, write_mask: ColorWrites::ALL })).collect();
		g.device.create_render_pipeline(&RenderPipelineDescriptor {
			label: Some(p.vs),
			layout: Some(&layout),
			vertex: VertexState { module, entry_point: Some(p.vs), compilation_options: Default::default(), buffers: &[] },
			fragment: Some(FragmentState { module, entry_point: Some(p.fs), compilation_options: Default::default(), targets: &targets }),
			primitive: PrimitiveState::default(),
			depth_stencil: p.depth.map(|(write, cmp)| DepthStencilState { format: F_DEPTH, depth_write_enabled: Some(write), depth_compare: Some(cmp), stencil: Default::default(), bias: Default::default() }),
			multisample: Default::default(),
			multiview_mask: None,
			cache: None,
		})
	})
}
fn tv(v: &TextureView) -> BindingResource<'_> {
	BindingResource::TextureView(v)
}
fn target(v: &TextureView, clear: Option<Color>) -> Option<RenderPassColorAttachment<'_>> {
	Some(RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: Operations { load: clear.map_or(LoadOp::Load, LoadOp::Clear), store: StoreOp::Store } })
}
fn depth(v: &TextureView, write: bool) -> RenderPassDepthStencilAttachment<'_> {
	RenderPassDepthStencilAttachment { view: v, depth_ops: write.then_some(Operations { load: LoadOp::Clear(0.0), store: StoreOp::Store }), stencil_ops: None }
}
fn fill<T: Pod>(g: &Gpu, b: &mut Buffer, data: &[T]) {
	let d: &[u8] = bytemuck::cast_slice(data);
	if b.size() < d.len() as u64 {
		*b = g.buffer("view data", d.len() as u64 * 5 / 4, BufferUsages::STORAGE | BufferUsages::COPY_DST);
	}
	if !d.is_empty() {
		g.queue.write_buffer(b, 0, d);
	}
}
fn halton(mut i: u32, b: u32) -> f32 {
	let (mut f, mut r) = (1.0, 0.0);
	while i > 0 {
		f /= b as f32;
		r += f * (i % b) as f32;
		i /= b;
	}
	r
}
fn hue(x: f32) -> Vec3 {
	let h = x * 6.0;
	let c = Vec3::new((h - 3.0).abs() - 1.0, 2.0 - (h - 2.0).abs(), 2.0 - (h - 4.0).abs()).clamp(Vec3::ZERO, Vec3::ONE);
	Vec3::splat(0.35) + c * 0.4
}
/// Colour of a number from 0 to 1: blue, cyan, green, yellow, red.
pub fn warmth(w: f32) -> Vec4 {
	const C: [Vec3; 5] = [Vec3::new(0.05, 0.08, 0.62), Vec3::new(0.05, 0.62, 0.80), Vec3::new(0.12, 0.72, 0.20), Vec3::new(0.93, 0.83, 0.12), Vec3::new(0.86, 0.10, 0.06)];
	let t = w.clamp(0.0, 1.0) * 4.0;
	let i = (t as usize).min(3);
	C[i].lerp(C[i + 1], t - i as f32).extend(1.0)
}
fn pack(c: Vec4) -> u32 {
	let b = (c.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5).to_array().map(|x| x as u8);
	u32::from_le_bytes(b)
}
