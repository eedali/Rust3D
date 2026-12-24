//! The path tracer in the viewport: what it has so far is cleaned in the background, so that the first samples already look
//! like a picture. And the light of the material preview.
use crate::denoise::{self, Lent};
use crate::tracer::{Layers, PendingLayers, Session, Tracer};
use anyhow::Result;
use glam::{Mat3, Quat, Vec3};
use parking_lot::Mutex;
use r3d_core::{Document, Light, LightKind, Object, RotationMode, World, WorldKind};
use r3d_gpu::Gpu;
use r3d_gpu::wgpu::{Buffer, BufferUsages};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Instant;

/// A cleaned picture on the card: colour and cover per pixel.
pub struct Clean {
	pub buffer: Buffer,
	pub width: u32,
	pub height: u32,
	/// what it shows: the number given to `send`
	pub key: u64,
	pub samples: u32,
	pub at: Instant,
	/// everything that came with it, when the run was asked for passes
	pub layers: Option<Arc<Layers>>,
}
struct Work {
	layers: PendingLayers,
	key: u64,
	samples: u32,
}
/// A thread with a denoiser of its own.
pub struct Live {
	to: SyncSender<Work>,
	busy: Arc<AtomicBool>,
	out: Arc<Mutex<Option<Arc<Clean>>>>,
	/// the denoiser is missing or broken; the picture stays noisy
	error: Arc<Mutex<Option<String>>>,
	sent: (u64, u32),
}
impl Live {
	/// `wake` is called whenever a new picture is ready.
	pub fn new(gpu: Arc<Gpu>, wake: impl Fn() + Send + 'static) -> Result<Live> {
		let (to, from) = sync_channel::<Work>(1);
		let (busy, out, error) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
		let (b, o, e) = (busy.clone(), out.clone(), error.clone());
		std::thread::Builder::new().name("live".into()).spawn(move || {
			let mut d: Option<Lent> = None;
			// two buffers take turns, so that the one on the screen is left alone
			let mut pool: [Option<Buffer>; 2] = [None, None];
			let mut turn = 0;
			for w in from {
				let run = || -> Result<Clean> {
					let l = w.layers.wait(&gpu)?;
					let d = match &mut d {
						Some(d) => d,
						None => d.insert(denoise::lend(true)?),
					};
					let c = d.run(l.width, l.height, &l.color, &l.albedo, &l.normal)?;
					let v: Vec<[f32; 4]> = c.as_chunks::<3>().0.iter().zip(&l.alpha).map(|(c, a)| [c[0], c[1], c[2], *a]).collect();
					turn ^= 1;
					let bytes = v.len() as u64 * 16;
					let b = pool[turn].take().filter(|b| b.size() >= bytes && b.size() < bytes * 3).unwrap_or_else(|| gpu.buffer("clean", bytes, BufferUsages::STORAGE | BufferUsages::COPY_DST));
					gpu.queue.write_buffer(&b, 0, bytemuck::cast_slice(&v));
					pool[turn] = Some(b.clone());
					Ok(Clean { buffer: b, width: l.width as u32, height: l.height as u32, key: w.key, samples: w.samples, at: Instant::now(), layers: (!l.more.is_empty()).then(|| Arc::new(l)) })
				};
				match run() {
					Ok(c) => *o.lock() = Some(Arc::new(c)),
					Err(x) => *e.lock() = Some(format!("{x:#}")),
				}
				b.store(false, Ordering::Release);
				wake();
			}
		})?;
		Ok(Live { to, busy, out, error, sent: (0, 0) })
	}
	/// Clean what this run has so far, unless that is happening already or would hardly change anything.
	pub fn send(&mut self, t: &Tracer, s: &Session, key: u64) -> Result<bool> {
		let last = self.sent;
		let news = last.0 != key || s.done >= last.1 * 2 || s.done >= s.job.samples && last.1 < s.done;
		if s.done == 0 || !news || self.error.lock().is_some() || self.busy.swap(true, Ordering::AcqRel) {
			return Ok(false);
		}
		self.sent = (key, s.done);
		let w = Work { layers: t.read(s)?, key, samples: s.done };
		if self.to.try_send(w).is_err() {
			self.busy.store(false, Ordering::Release);
		}
		Ok(true)
	}
	pub fn clean(&self) -> Option<Arc<Clean>> {
		self.out.lock().clone()
	}
	pub fn busy(&self) -> bool {
		self.busy.load(Ordering::Acquire)
	}
	pub fn error(&self) -> Option<String> {
		self.error.lock().clone()
	}
}

/// A number for everything the light of a document depends on. What is done to the finished picture, the graph of the
/// compositor and the grade, does not change it.
#[derive(Default)]
pub struct Cause {
	scenes: u64,
	hash: u64,
}
impl Cause {
	pub fn of(&mut self, doc: &Document) -> u64 {
		if self.scenes != doc.scenes.stamp() || self.hash == 0 {
			let mut h = rustc_hash::FxHasher::default();
			for (id, s) in doc.scenes.iter() {
				let s = r3d_core::Scene { compositor: Default::default(), grade: Default::default(), ..s.clone() };
				(id.idx, serde_json::to_vec(&s).unwrap_or_default()).hash(&mut h);
			}
			(self.scenes, self.hash) = (doc.scenes.stamp(), h.finish() | 1);
		}
		let rest = Document { scenes: Default::default(), ..doc.clone() };
		rest.stamp().wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ self.hash
	}
}

/// The scene as the realtime engine sees it: few samples and short light paths, cleaned up afterwards.
pub fn realtime(doc: &Document) -> Document {
	let mut d = doc.clone();
	let s = d.active_scene_mut();
	let get = |n: &str, or: i64| s.realtime.get(n).and_then(|v| v.as_i64()).unwrap_or(or).clamp(1, 1 << 20) as i32;
	let (samples, bounces) = (get("samples", 16), get("bounces", 4));
	let r = &mut s.render;
	(r.samples, r.preview_samples) = (samples, samples);
	// glass needs longer paths than mirrors do
	r.max_bounces = r.max_bounces.min(bounces * 3 - 1);
	r.diffuse_bounces = r.diffuse_bounces.min(bounces.min(2) - 1);
	r.glossy_bounces = r.glossy_bounces.min(bounces - 1);
	r.clamp_indirect = if r.clamp_indirect > 0.0 { r.clamp_indirect.min(8.0) } else { 8.0 };
	r.denoise = true;
	d
}

/// The scene in neutral studio light: its own lights are off, three soft boxes stand round what is there.
pub fn preview(doc: &Document, center: Vec3, radius: f32, turn: f32) -> Document {
	let mut d = doc.clone();
	let lights: Vec<_> = d.objects.iter().filter(|o| o.1.data.is_some_and(|r| r.kind == r3d_core::DataKind::Light)).map(|o| o.0).collect();
	for l in lights {
		if let Some(o) = d.objects.get_mut(l) {
			(o.hide_render, o.hide_viewport) = (true, true);
		}
	}
	let r = radius.max(1e-4);
	let spin = Quat::from_rotation_z(turn);
	// where from, width, height, brightness, colour
	for (at, w, h, power, color) in [
		(Vec3::new(-2.2, -2.6, 3.0), 2.6, 2.0, 6.5, Vec3::new(1.0, 0.98, 0.95)),
		(Vec3::new(3.6, 0.4, 1.6), 1.2, 3.2, 3.6, Vec3::new(0.93, 0.97, 1.0)),
		(Vec3::new(-0.8, 3.8, 2.4), 3.6, 0.9, 7.0, Vec3::ONE),
	] {
		let l = d.add(Light { name: "Preview".into(), kind: LightKind::Card, color, power, size_x: w * r, size_y: h * r, feather: 0.35, core: 1.2, ..Default::default() });
		let mut o = Object::new("Preview", Some(l.into()));
		let p = spin * at;
		let n = -p.normalize();
		let u = Vec3::Z.cross(n).normalize();
		o.location = center + p * r * 1.5;
		o.rotation_mode = RotationMode::Quaternion;
		o.rotation_quaternion = Quat::from_mat3(&Mat3::from_cols(u, n.cross(u), n)).normalize();
		d.spawn(o, None);
	}
	let w = d.add(World {
		name: "Preview".into(),
		kind: WorldKind::Studio,
		top: Vec3::new(0.62, 0.66, 0.72),
		side: Vec3::new(0.24, 0.25, 0.27),
		low: Vec3::new(0.09, 0.085, 0.08),
		use_backdrop: true,
		backdrop: Vec3::splat(0.045),
		backdrop_tilt: 0.3,
		..Default::default()
	});
	let s = d.scene;
	if let Some(s) = d.scenes.get_mut(s) {
		s.world = w;
		let g = &mut s.grade;
		(g.exposure, g.iris, g.glow, g.vignette, g.grain) = (0.0, 0.0, 0.0, 0.0, 0.0);
		s.render.max_bounces = s.render.max_bounces.min(7);
	}
	d
}
