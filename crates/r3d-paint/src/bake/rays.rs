//! Many rays round many places at once on the graphics card: the same sums `Job::feel` makes, some fifty times faster.
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use r3d_gpu::Gpu;
use r3d_gpu::wgpu::*;
use std::sync::Arc;

/// Rays in one go: more would keep the card from drawing the screen for too long.
const ONCE: u64 = 1 << 24;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Place {
	pub p: [f32; 3],
	/// where the even points begin
	pub turn_x: f32,
	pub n: [f32; 3],
	pub turn_y: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Head {
	/// 0 occlusion, 1 thickness, 2 height of the surface, 3 only what is higher
	what: u32,
	from: u32,
	to: u32,
	count: u32,
	distance: f32,
	up: f32,
	pad: [f32; 2],
}
pub struct Rays {
	gpu: Arc<Gpu>,
	pipe: ComputePipeline,
	layout: BindGroupLayout,
	tlas: Tlas,
}
const CODE: &str = "enable wgpu_ray_query;
struct Head { what: u32, first: u32, end: u32, count: u32, distance: f32, up: f32, a: f32, b: f32 }
struct Place { p: vec3f, tx: f32, n: vec3f, ty: f32 }
@group(0) @binding(0) var<uniform> h: Head;
@group(0) @binding(1) var<storage, read> places: array<Place>;
@group(0) @binding(2) var<storage, read_write> sums: array<f32>;
@group(0) @binding(3) var tlas: acceleration_structure;
fn ray(o: vec3f, d: vec3f, far: f32, flags: u32) -> f32 {
	var q: ray_query;
	rayQueryInitialize(&q, tlas, RayDesc(RAY_FLAG_FORCE_OPAQUE | flags, 0xffu, 0., far, o, d));
	while (rayQueryProceed(&q)) {}
	let i = rayQueryGetCommittedIntersection(&q);
	return select(i.t, -1., i.kind == RAY_QUERY_INTERSECTION_NONE);
}
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) g: vec3u) {
	let k = g.x + g.y * 4194240u;
	if (k >= h.count) { return; }
	let w = places[k]; let n = w.n;
	// two directions across (Duff et al. 2017)
	let s = select(-1., 1., n.z >= 0.); let a = -1. / (s + n.z); let b = n.x * n.y * a;
	let x = vec3f(b, s + n.y * n.y * a, -n.y); let y = cross(n, x);
	var sum = 0.;
	for (var i = h.first; i < h.end; i++) {
		let u = fract(vec2f(.7548777, .5698403) * f32(i + 1u) + vec2f(w.tx, w.ty));
		let r = sqrt(u.x); let t = u.y * 6.2831855; let side = x * (r * cos(t)) + y * (r * sin(t));
		let c = n * sqrt(max(1. - u.x, 0.));
		if (h.what == 0u) { sum += select(0., 1., ray(w.p + n * h.up, side + c, h.distance, RAY_FLAG_TERMINATE_ON_FIRST_HIT) < 0.); }
		else if (h.what == 1u) { let d = ray(w.p - n * h.up, side - c, h.distance, 0u); sum += select(d / h.distance, 1., d < 0.); }
		else {
			let d = ray(w.p + (side + n) * h.distance, -n, h.distance * 2., 0u);
			let v = select(1. - d / h.distance, -1., d < 0.);
			sum += select(v, max(v, 0.), h.what == 3u);
		}
	}
	sums[k] += sum;
}";
impl Rays {
	/// None: the card cannot do it, or has no room.
	pub fn new(tris: &[[Vec3; 3]]) -> Option<Rays> {
		let gpu = Gpu::shared().ok().filter(|g| g.ray && !tris.is_empty())?;
		let bytes = std::mem::size_of_val(tris) as u64;
		let l = gpu.device.limits();
		if bytes > l.max_buffer_size || tris.len() as u64 > l.max_blas_primitive_count as u64 {
			return None;
		}
		Self::make(gpu, tris).inspect_err(|e| log::warn!("rays go without the graphics card: {e:#}")).ok()
	}
	fn make(gpu: Arc<Gpu>, tris: &[[Vec3; 3]]) -> Result<Rays> {
		let size = BlasTriangleGeometrySizeDescriptor { vertex_format: VertexFormat::Float32x3, vertex_count: tris.len() as u32 * 3, index_format: None, index_count: None, flags: AccelerationStructureGeometryFlags::OPAQUE };
		let update = AccelerationStructureUpdateMode::Build;
		let flags = AccelerationStructureFlags::PREFER_FAST_TRACE;
		let tlas = gpu.checked("ray tracing structure", || {
			let v = gpu.buffer_with("triangles", tris.as_flattened(), BufferUsages::BLAS_INPUT);
			let blas = gpu.device.create_blas(&CreateBlasDescriptor { label: Some("bake"), flags, update_mode: update }, BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] });
			let mut tlas = gpu.device.create_tlas(&CreateTlasDescriptor { label: Some("bake"), max_instances: 1, flags, update_mode: update });
			tlas[0] = Some(TlasInstance::new(&blas, [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], 0, 0xff));
			let g = BlasTriangleGeometry { size: &size, vertex_buffer: &v, first_vertex: 0, vertex_stride: 12, index_buffer: None, first_index: None, transform_buffer: None, transform_buffer_offset: None };
			let mut e = gpu.encoder("bake");
			e.build_acceleration_structures([&BlasBuildEntry { blas: &blas, geometry: BlasGeometries::TriangleGeometries(vec![g]) }], []);
			gpu.submit_structures(e)?;
			let mut e = gpu.encoder("bake");
			e.build_acceleration_structures([], [&tlas]);
			gpu.submit(e);
			anyhow::Ok(tlas)
		})??;
		let store = |read_only| BindingType::Buffer { ty: BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None };
		let uniform = BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
		let layout = gpu.layout("bake", ShaderStages::COMPUTE, &[uniform, store(true), store(false), BindingType::AccelerationStructure { vertex_return: false }]);
		let pipe = gpu.compute("bake", &gpu.shader("bake", CODE)?, "main", &[&layout])?;
		Ok(Rays { gpu, pipe, layout, tlas })
	}
	/// The mean over `samples` rays for every place.
	pub fn feel(&self, what: u32, places: &[Place], samples: u32, distance: f32, up: f32) -> Result<Vec<f32>> {
		if places.is_empty() {
			return Ok(Vec::new());
		}
		let g = &*self.gpu;
		let n = places.len() as u32;
		let sums = g.checked("bake", || (g.storage("places", places), g.buffer("sums", n as u64 * 4, BufferUsages::STORAGE | BufferUsages::COPY_SRC)))?;
		let step = (ONCE / n as u64).clamp(1, samples as u64) as u32;
		let mut from = 0;
		while from < samples {
			let to = (from + step).min(samples);
			let u = g.uniform("bake", &Head { what, from, to, count: n, distance, up, pad: [0.0; 2] });
			let b = g.bind("bake", &self.layout, &[u.as_entire_binding(), sums.0.as_entire_binding(), sums.1.as_entire_binding(), BindingResource::AccelerationStructure(&self.tlas)]);
			let mut e = g.encoder("bake");
			{
				let mut p = e.begin_compute_pass(&Default::default());
				p.set_pipeline(&self.pipe);
				p.set_bind_group(0, &b, &[]);
				let groups = n.div_ceil(64);
				p.dispatch_workgroups(groups.min(65535), groups.div_ceil(65535), 1);
			}
			// one after the other, so the screen gets its turn
			let i = g.submit(e);
			g.wait(Some(i))?;
			from = to;
		}
		let k = 1.0 / samples as f32;
		Ok(g.read::<f32>(&sums.1, 0, n as u64 * 4)?.into_iter().map(|s| s * k).collect())
	}
}
