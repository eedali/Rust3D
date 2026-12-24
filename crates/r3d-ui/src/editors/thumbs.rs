//! Small pictures of films, stills, scenes, drawings and titles along their strips, and opened sounds for their
//! waveforms. They are made beside the window and lie in one texture, those longest unused make room.
use crate::cx::Cx;
use egui::epaint::Mesh;
use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use parking_lot::{Condvar, Mutex};
use r3d_comp::seq::media::{self, FileId};
use r3d_comp::seq::{self, sound};
use r3d_core::{Document, Id, Scene, Strip};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const W: usize = 128;
const H: usize = 72;
const COLUMNS: usize = 16;
const LINES: usize = 24;

type Key = (FileId, i64);
/// A picture of a file, or of an edit at a frame.
#[derive(Clone)]
enum Of {
	File(PathBuf),
	Edit(Arc<Alone>, f64),
}
/// The scene with a single strip in its edit.
struct Alone {
	doc: Document,
	scene: Id<Scene>,
	base: Option<PathBuf>,
}
/// What is known about a strip without a file.
#[derive(Default)]
struct Own {
	/// the document it was looked at in
	stamp: u64,
	alone: Option<Arc<Alone>>,
	/// numbers of the pictures along the strip, and those that were shown last
	marks: FxHashMap<i64, FileId>,
	shown: FxHashMap<i64, FileId>,
}
/// The sound of a file instead of a picture.
const SOUND: i64 = -1;
struct Slot {
	key: Key,
	used: u64,
	size: [usize; 2],
}
struct Made {
	key: Key,
	size: [usize; 2],
	/// nothing when it could not be read
	px: Vec<Color32>,
}
#[derive(Default)]
struct Desk {
	wants: Vec<(Of, Key)>,
	made: Vec<Made>,
	/// somebody is at work
	up: bool,
}
#[derive(Default)]
struct Film {
	aspect: f32,
	by: BTreeMap<i64, usize>,
}
#[derive(Default)]
pub struct Thumbs {
	tex: Option<TextureHandle>,
	slots: Vec<Slot>,
	films: FxHashMap<FileId, Film>,
	bad: FxHashSet<Key>,
	own: FxHashMap<String, Own>,
	wants: Vec<(Of, Key)>,
	desk: Arc<(Mutex<Desk>, Condvar)>,
	tick: u64,
}
fn make(of: &Of, key: Key) -> Made {
	let none = Made { key, size: [0, 0], px: Vec::new() };
	let p = match of {
		Of::File(p) => p,
		Of::Edit(a, time) => {
			let Some(sc) = a.doc.get(a.scene) else { return none };
			let (w, h) = seq::size_of(sc);
			let k = (W as f64 / w as f64).min(H as f64 / h as f64);
			let size = [((w as f64 * k) as usize).max(1), ((h as f64 * k) as usize).max(1)];
			let scenes = seq::scenes();
			let mut scene = |s: &seq::Shot| scenes(s);
			let mut c = seq::Ctx { draft: true, quick: true, ..seq::Ctx::new(a.base.as_deref(), &mut scene) };
			let p = seq::frame_of(&a.doc, a.scene, *time, (size[0], size[1]), &mut c);
			if !c.problems.is_empty() {
				return none;
			}
			return Made { key, size, px: p.rgba8().as_chunks::<4>().0.iter().map(|c| Color32::from_rgb(c[0], c[1], c[2])).collect() };
		}
	};
	if key.1 == SOUND {
		// failing is remembered, the rest comes from the sound itself
		let Ok(t) = sound::track(p) else { return none };
		if !t.len().1 {
			// look again in a moment, when more of it has been read
			std::thread::sleep(Duration::from_millis(60));
		}
		return Made { size: [1, 1], ..none };
	}
	let Ok(t) = media::thumb(p, key.1 as f64 / 4.0 + 0.01) else { return none };
	let k = (W as f32 / t.width as f32).min(H as f32 / t.height as f32).min(1.0);
	let size = [((t.width as f32 * k) as usize).max(1), ((t.height as f32 * k) as usize).max(1)];
	let b = t.rgba8();
	let at = |x: usize, y: usize| {
		let i = (y.min(t.height - 1) * t.width + x.min(t.width - 1)) * 4;
		[b[i], b[i + 1], b[i + 2], b[i + 3]].map(|v| v as f32)
	};
	let px = (0..size[0] * size[1])
		.map(|i| {
			// the mean of four places in the pixel
			let (x, y) = ((i % size[0]) as f32, (i / size[0]) as f32);
			let s = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)].map(|d| at(((x + d.0) / k) as usize, ((y + d.1) / k) as usize));
			let m = [0, 1, 2, 3].map(|c| (s.iter().map(|s| s[c]).sum::<f32>() * 0.25 + 0.5) as u8);
			Color32::from_rgba_unmultiplied(m[0], m[1], m[2], m[3])
		})
		.collect();
	Made { key, size, px }
}

impl Thumbs {
	/// Take what was made since the last frame.
	pub fn begin(&mut self, ctx: &egui::Context) {
		self.tick += 1;
		self.wants.clear();
		let l = std::mem::take(&mut self.desk.0.lock().made);
		for m in l {
			self.keep(ctx, m);
		}
	}
	fn keep(&mut self, ctx: &egui::Context, m: Made) {
		if m.key.1 == SOUND {
			if m.size[0] == 0 {
				self.bad.insert(m.key);
			}
			return;
		}
		if m.px.is_empty() {
			self.bad.insert(m.key);
			return;
		}
		if self.slots.iter().any(|s| s.key == m.key) {
			return;
		}
		let i = if self.slots.len() < COLUMNS * LINES {
			self.slots.push(Slot { key: m.key, used: self.tick, size: m.size });
			self.slots.len() - 1
		} else {
			let i = (0..self.slots.len()).min_by_key(|i| self.slots[*i].used).unwrap();
			let old = std::mem::replace(&mut self.slots[i], Slot { key: m.key, used: self.tick, size: m.size });
			if let Some(f) = self.films.get_mut(&old.key.0) {
				f.by.remove(&old.key.1);
			}
			i
		};
		let f = self.films.entry(m.key.0).or_default();
		f.aspect = m.size[0] as f32 / m.size[1] as f32;
		f.by.insert(m.key.1, i);
		let tex = self.tex.get_or_insert_with(|| ctx.load_texture("thumbs", ColorImage::filled([W * COLUMNS, H * LINES], Color32::BLACK), TextureOptions::LINEAR));
		tex.set_partial([i % COLUMNS * W, i / COLUMNS * H], ColorImage::new(m.size, m.px), TextureOptions::LINEAR);
	}
	/// Width of the pictures of a file as a share of their height.
	pub fn aspect(&self, id: FileId) -> f32 {
		self.films.get(&id).map_or(16.0 / 9.0, |f| f.aspect)
	}
	fn want(&mut self, p: Of, key: Key) {
		if self.wants.len() < 400 && !self.bad.contains(&key) && !self.wants.iter().any(|w| w.1 == key) {
			self.wants.push((p, key));
		}
	}
	/// The picture at a second of a file; the nearest one there is while it is being made.
	fn find(&mut self, p: &Path, id: FileId, t: f64) -> Option<usize> {
		let k = media::step(p, t);
		let f = self.films.get(&id);
		if let Some(i) = f.and_then(|f| f.by.get(&k)).copied() {
			self.slots[i].used = self.tick;
			return Some(i);
		}
		let near = f.and_then(|f| f.by.range(..k).next_back().into_iter().chain(f.by.range(k..).next()).min_by_key(|x| x.0.abs_diff(k)).map(|x| *x.1));
		self.want(Of::File(p.into()), (id, k));
		near
	}
	/// Fill a rectangle with pictures one after the other. `at`: the second of the file at a place on the screen.
	pub fn strip(&mut self, mesh: &mut Mesh, p: &Path, r: Rect, clip: Rect, at: &dyn Fn(f32) -> f64) {
		let Some(id) = media::file(p) else { return };
		self.row(mesh, self.aspect(id), r, clip, &mut |me, x| me.find(p, id, at(x)));
	}
	/// The same for a scene, a drawing or a title. `at`: the frame of the strip at a place on the screen. `calm`: the
	/// document has rested for a moment; until then the old pictures stay.
	#[allow(clippy::too_many_arguments)]
	pub fn own(&mut self, mesh: &mut Mesh, doc: &Document, s: &Strip, base: Option<&Path>, r: Rect, clip: Rect, calm: bool, at: &dyn Fn(f32) -> f64) {
		let mut o = self.own.remove(&s.name).unwrap_or_default();
		if calm && (o.alone.is_none() || o.stamp != doc.stamp()) {
			let mut d = doc.clone();
			// as it is without its place, its looks and its keys
			let plain = Strip { name: "\u{1}".into(), kind: s.kind.clone(), channel: 1, start: s.start, length: s.length, offset: s.offset, source_length: s.source_length, source_first: s.source_first, speed: s.speed, retime: s.retime.clone(), scene: s.scene, camera: s.camera, drawing: s.drawing, params: s.params.clone(), fit: s.fit, ..Default::default() };
			let scene = d.scene;
			if let Some(sc) = d.scenes.get_mut(scene) {
				sc.strips = vec![plain].into();
				sc.channels = Default::default();
			}
			(o.stamp, o.alone) = (doc.stamp(), Some(Arc::new(Alone { doc: d, scene, base: base.map(Into::into) })));
			o.marks.clear();
		}
		if let Some(a) = o.alone.clone() {
			// a title is best seen in its middle; of the others there are up to eight
			let every = if s.kind == "text" { s.length } else { (s.length / 8.0).max(12.0) }.max(1.0);
			let size = a.doc.get(a.scene).map_or((16, 9), seq::size_of);
			self.row(mesh, size.0 as f32 / size.1.max(1) as f32, r, clip, &mut |me, x| {
				let k = (at(x).clamp(0.0, (s.length - 1.0).max(0.0)) / every) as i64;
				let time = s.start + ((k as f64 + 0.5) * every).min(s.length - 1.0).max(0.0).floor();
				let id = *o.marks.entry(k).or_insert_with(|| seq::mark(&a.doc, a.scene, time, a.base.as_deref()));
				if !me.films.get(&id).is_some_and(|f| f.by.contains_key(&0)) {
					if calm {
						me.want(Of::Edit(a.clone(), time), (id, 0));
					}
				} else {
					o.shown.insert(k, id);
				}
				let i = *me.films.get(o.shown.get(&k)?)?.by.get(&0)?;
				me.slots[i].used = me.tick;
				Some(i)
			});
		}
		self.own.insert(s.name.clone(), o);
	}
	/// Pictures side by side; `find` says which one belongs at a place on the screen.
	fn row(&mut self, mesh: &mut Mesh, aspect: f32, r: Rect, clip: Rect, find: &mut dyn FnMut(&mut Thumbs, f32) -> Option<usize>) {
		let see = r.intersect(clip);
		if see.width() < 2.0 || see.height() < 8.0 {
			return;
		}
		let w = (r.height() * aspect).max(8.0);
		let first = ((see.left() - r.left()) / w).floor() as i32;
		for i in first..first + (see.width() / w).ceil() as i32 + 2 {
			let x = r.left() + i as f32 * w;
			if x >= see.right() {
				break;
			}
			let Some(s) = find(self, x) else { continue };
			let q = Rect::from_min_size(Pos2::new(x, r.top()), Vec2::new(w, r.height()));
			let c = q.intersect(see);
			if c.width() <= 0.0 || c.height() <= 0.0 {
				continue;
			}
			let size = self.slots[s].size;
			let all = Vec2::new((W * COLUMNS) as f32, (H * LINES) as f32);
			let o = Vec2::new((s % COLUMNS * W) as f32, (s / COLUMNS * H) as f32);
			// half a pixel stays free, so that neighbours do not shine in
			let uv = |p: Pos2| {
				let k = (p - q.min) / q.size();
				((o + Vec2::splat(0.5) + k * (Vec2::new(size[0] as f32, size[1] as f32) - Vec2::splat(1.0))) / all).to_pos2()
			};
			mesh.texture_id = self.tex.as_ref().map_or(mesh.texture_id, |t| t.id());
			mesh.add_rect_with_uv(c, Rect::from_min_max(uv(c.min), uv(c.max)), Color32::WHITE);
		}
	}
	/// Lowest and highest values of a sound, `per` seconds for each; it is opened when it was not yet.
	pub fn wave(&mut self, p: &Path, from: f64, per: f64, n: usize) -> Option<Vec<Option<sound::Pair>>> {
		let id = media::file(p)?;
		if self.bad.contains(&(id, SOUND)) {
			return None;
		}
		let w = sound::waveform(p, from, per, n);
		if w.as_ref().is_none_or(|w| w.iter().any(Option::is_none)) {
			self.want(Of::File(p.into()), (id, SOUND));
		}
		w
	}
	/// Have made what was missing.
	pub fn end(&mut self, cx: &Cx) {
		if self.wants.is_empty() {
			self.desk.0.lock().wants.clear();
			return;
		}
		if cx.patient {
			for (p, k) in std::mem::take(&mut self.wants) {
				if k.1 == SOUND {
					// all of it, so that the picture of the window is the same every time
					if let Of::File(p) = &p {
						let _ = sound::track(p).map(|t| t.finish());
					}
				}
				let m = make(&p, k);
				self.keep(&cx.ctx, m);
			}
			media::close_thumb();
			cx.ctx.request_repaint();
			return;
		}
		// what has left the screen is forgotten; one film after the other, forwards
		self.wants.sort_by_key(|w| w.1);
		let mut d = self.desk.0.lock();
		d.wants = std::mem::take(&mut self.wants);
		d.wants.reverse();
		if d.up {
			self.desk.1.notify_one();
			return;
		}
		let (desk, ctx) = (self.desk.clone(), cx.ctx.clone());
		d.up = std::thread::Builder::new()
			.name("thumbs".into())
			.spawn(move || loop {
				let mut d = desk.0.lock();
				let Some((p, k)) = d.wants.pop() else {
					// files must not stay open for long: somebody may want to write them
					if desk.1.wait_for(&mut d, Duration::from_secs(1)).timed_out() && d.wants.is_empty() {
						d.up = false;
						media::close_thumb();
						return;
					}
					continue;
				};
				drop(d);
				let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&p, k))).unwrap_or(Made { key: k, size: [0, 0], px: Vec::new() });
				desk.0.lock().made.push(m);
				ctx.request_repaint();
			})
			.is_ok();
	}
}
