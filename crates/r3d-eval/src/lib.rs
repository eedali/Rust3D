//! The evaluated scene: what the document looks like at one instant. Animation, drivers, constraints, modifiers and
//! instances are resolved here; results are cached by what they were made from, so only changes are recomputed.
mod parts;
mod world;

use glam::{Mat3, Mat4, Vec3};
use parking_lot::Mutex;
use r3d_anim::Plan;
use r3d_core::defs::{self, DefKind};
use r3d_core::random;
use r3d_core::{AttrData, Camera, Collection, ColorSpace, DataKind, DataRef, Document, Id, Image, ImageSource, InstanceKind, Lens, Light, Material, Mesh, Modifier, Object, Pixels, Value, Volume};
use r3d_geom::modifier::{self, Geometry, ModCtx, Placed, Source};
use r3d_geom::TriMesh;
use r3d_geom::skin::Later;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;
pub use world::{ConstraintCtx, Pose, World, blend, register_constraint, register_pose, targets};

/// One thing to draw.
#[derive(Clone, Debug)]
pub struct Instance {
	pub object: Id<Object>,
	/// the object whose transform moves this one (itself, or whatever placed the copy)
	pub root: Id<Object>,
	/// tells copies of one object apart, and stays the same from frame to frame
	pub copy: u64,
	pub mesh: Arc<TriMesh>,
	pub matrix: Mat4,
	pub materials: Vec<Option<Id<Material>>>,
	pub random: f32,
	/// smoke inside; `mesh` is only the box round it
	pub volume: Option<Arc<Volume>>,
	/// what the nodes that placed this copy stored on it, and which entry is its own
	pub given: Option<Given>,
}
impl Instance {
	/// The same thing in another frame says the same.
	pub fn who(&self) -> (Id<Object>, Id<Object>, u64) {
		(self.object, self.root, self.copy)
	}
}
#[derive(Clone, Debug)]
pub struct Given {
	pub list: Arc<BTreeMap<String, AttrData>>,
	pub at: u32,
}
impl Given {
	pub fn get(&self, name: &str) -> Option<glam::Vec4> {
		let a = self.list.get(name).filter(|a| (self.at as usize) < a.len())?;
		let v = a.get4(self.at as usize);
		// only colours have a cover
		Some(if matches!(a, AttrData::Vec4(_)) { v } else { v.truncate().extend(1.0) })
	}
}
#[derive(Clone, Debug)]
pub struct LightInstance {
	pub object: Id<Object>,
	pub light: Id<Light>,
	pub matrix: Mat4,
	pub random: f32,
}

pub struct EvalScene {
	/// the document with all animation applied
	pub doc: Document,
	pub time: f64,
	pub world: World,
	pub instances: Vec<Instance>,
	pub lights: Vec<LightInstance>,
	pub camera: Option<Lens>,
	pub errors: Vec<(Id<Object>, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
	pub time: f64,
	/// render visibility and render levels instead of viewport ones
	pub render: bool,
	pub aspect: f32,
	/// use this camera instead of the scene's
	pub camera: Id<Object>,
}

/// What a cached geometry was made from.
#[derive(Clone, PartialEq)]
struct Made {
	data: Option<DataRef>,
	data_stamp: usize,
	extra: Vec<Value>,
	modifiers: Vec<Modifier>,
	render: bool,
	/// frame, for modifiers that depend on it
	time: f64,
	reads: Vec<(Id<Object>, u64)>,
}
struct Entry {
	made: Made,
	/// matrices of other objects relative to ours that were read
	placed: Vec<(Id<Object>, Mat4)>,
	geo: Later<Arc<Geometry>>,
	rest: Option<Rest>,
	tri: Option<Arc<TriMesh>>,
	/// strands, points and volumes that are shown beside the mesh
	more: Vec<Part>,
	/// a set of geometry of its own, not the geometry of an object
	own: bool,
	version: u64,
	error: Option<String>,
}

/// The geometry as the last modifier got it, for one that is likely to run again and again while the others need not.
#[derive(Clone)]
struct Rest {
	geo: Arc<Geometry>,
	/// how many of `reads` and `placed` were for the modifiers before
	seen: (usize, usize),
	error: Option<String>,
}

#[derive(Clone)]
struct Part {
	mesh: Arc<TriMesh>,
	materials: Vec<Id<Material>>,
	volume: Option<Arc<Volume>>,
}
/// `old`: what stood there a moment ago.
fn more(g: &Geometry, old: &[Part]) -> Vec<Part> {
	let part = |m: Mesh, volume| Part { materials: m.materials.clone(), mesh: Arc::new(TriMesh::new(&m)), volume };
	let strands = g.hair.as_ref().and_then(parts::strands).map(|m| part(m, None));
	let points = g.points.as_ref().filter(|p| p.verts() > 0).map(|p| Part { materials: p.materials.clone(), mesh: Arc::new(parts::balls(p, old.iter().map(|p| &*p.mesh).find(|m| m.of.is_some()))), volume: None });
	let volume = g.volume.as_ref().and_then(|v| parts::hull(v).map(|m| part(m, Some(Arc::new(v.clone())))));
	strands.into_iter().chain(points).chain(volume).collect()
}

/// Keeps results between calls. One per document that is shown or rendered.
#[derive(Default)]
pub struct Evaluator {
	cache: Mutex<FxHashMap<(Id<Object>, bool), Arc<Entry>>>,
	/// triangles by the arrays they were made from, shared by objects with the same data
	tris: Mutex<FxHashMap<usize, Arc<TriMesh>>>,
	plan: Mutex<Option<(u64, Arc<Plan>)>>,
	/// how many objects there were when the plan was made
	objects: std::sync::atomic::AtomicUsize,
	version: std::sync::atomic::AtomicU64,
	/// objects of the last frames: once nobody looks at them any more the next frame is written over them, which saves
	/// copying every animated object every time
	frames: Mutex<Vec<(u64, Arc<Plan>, r3d_core::Arena<Object>)>>,
	/// the pictures that films show now: file, number, how it was read, size and pixels
	reels: Mutex<FxHashMap<Id<Image>, Option<Reel>>>,
	/// longest wait for a simulation, in milliseconds; 0 waits until the frame is right. A window sets it.
	pub patience: std::sync::atomic::AtomicU32,
	/// an older state was shown because the right one was not there in time; whoever set `patience` asks again
	pub late: std::sync::atomic::AtomicBool,
	/// a graphics card moves meshes that hang on bones, so nothing is worked out here before somebody asks (`TriMesh::skin`)
	pub card: std::sync::atomic::AtomicBool,
}

type Reel = (std::path::PathBuf, i32, ColorSpace, Option<(i32, i32, Pixels)>);
fn reeled(i: &Image) -> bool {
	matches!(i.source, ImageSource::Movie | ImageSource::Sequence) && !i.path.is_empty()
}

/// Category of the modifiers that show a simulated state.
pub const PHYSICS: &str = "physics";
/// Hidden parameter of those modifiers: which state. A new state is a new value, so that caches notice.
pub const STATE: &str = ".state";
/// Vertex attribute in units of the object per second: how motion blur sees things whose corners change.
pub const VELOCITY: &str = "velocity";
pub struct StateCtx<'a> {
	pub eval: &'a Evaluator,
	pub doc: &'a Document,
	pub world: &'a World,
	pub object: Id<Object>,
	/// place in the stack of the object
	pub index: usize,
	pub options: &'a Options,
}
/// How simulations reach the evaluated scene.
#[derive(Clone, Copy)]
pub struct Live {
	/// fill `Document::live` for a time; the first document is the one before animation was applied
	pub at: fn(&Evaluator, &Document, &mut Document, f64),
	/// number of the state a modifier shows
	pub state: fn(&StateCtx) -> Option<i64>,
	pub moves: fn(&Document) -> bool,
}
static LIVE: parking_lot::RwLock<Option<Live>> = parking_lot::RwLock::new(None);
pub fn register_live(l: Live) {
	*LIVE.write() = Some(l);
}
fn live() -> Option<Live> {
	*LIVE.read()
}

/// What is on show, for placing it.
struct Shown<'a> {
	doc: &'a Document,
	world: &'a World,
	o: &'a Options,
	visible: &'a [(Id<Object>, Id<Collection>)],
	made: &'a [Option<Arc<Entry>>],
	/// objects that a parent repeats, by that parent
	kids: FxHashMap<Id<Object>, Vec<usize>>,
}
impl Evaluator {
	pub fn new() -> Self {
		r3d_geom::init();
		Self::default()
	}
	pub fn plan(&self, doc: &Document) -> Arc<Plan> {
		let mut p = self.plan.lock();
		if p.as_ref().is_none_or(|p| p.0 != doc.stamp()) {
			// what was made of deleted objects goes with them
			let count = doc.objects.len();
			if count < self.objects.swap(count, std::sync::atomic::Ordering::Relaxed) {
				self.cache.lock().retain(|(o, _), _| doc.objects.get(*o).is_some());
			}
		}
		match &mut *p {
			Some((s, p)) if *s == doc.stamp() => p.clone(),
			// something else changed, the playhead for example
			Some((s, p)) if p.fits(doc) => {
				*s = doc.stamp();
				p.clone()
			}
			_ => {
				let n = Arc::new(Plan::new(doc));
				*p = Some((doc.stamp(), n.clone()));
				n
			}
		}
	}
	/// The document at time `t`: animated values, and what the simulations have to say.
	pub fn at(&self, doc: &Document, t: f64) -> Document {
		let mut d = self.animated(doc, t);
		self.turn_pictures(&mut d, t);
		if let Some(l) = live() {
			(l.at)(self, doc, &mut d, t);
		}
		d
	}
	/// Does anything move with time?
	pub fn moves(&self, doc: &Document) -> bool {
		let clock = |t: &r3d_core::NodeTree| t.kind == r3d_core::TreeKind::Geometry && t.nodes.iter().any(|n| n.kind == "scene_time");
		!self.plan(doc).is_empty() || doc.images.iter().any(|i| reeled(i.1)) || doc.node_groups.iter().any(|g| clock(&g.1.nodes)) || live().is_some_and(|l| (l.moves)(doc))
	}
	/// Films and numbered pictures show the one that belongs to this frame.
	fn turn_pictures(&self, d: &mut Document, t: f64) {
		let l: Vec<Id<Image>> = d.images.iter().filter(|i| reeled(i.1)).map(|i| i.0).collect();
		let Some(r) = r3d_core::file::reels().filter(|_| !l.is_empty()) else { return };
		let mut kept = self.reels.lock();
		for id in l {
			let i = d.images.get(id).unwrap();
			let n = i.frame_count.max(1);
			// a moment of the open shutter belongs to its frame
			let k = (t + 0.5).floor() as i32 - i.frame_start;
			let k = if i.cyclic { k.rem_euclid(n) } else { k.clamp(0, n - 1) };
			let path = r3d_core::file::place(d, &i.path);
			let space = i.color_space;
			let now = kept.entry(id).or_default();
			if now.as_ref().is_none_or(|x| (&x.0, x.1, x.2) != (&path, k, space)) {
				let px = (r.frame)(&path, k, space).map_err(|e| log::warn!("{e:#}")).ok();
				*now = Some((path, k, space, px));
			}
			if let Some((w, h, px)) = now.as_ref().and_then(|x| x.3.clone()) {
				let i = d.images.get_mut(id).unwrap();
				(i.width, i.height, i.pixels) = (w, h, px);
			}
		}
	}
	/// The document with the animated values of time `t` in it, without simulations.
	pub fn animated(&self, doc: &Document, t: f64) -> Document {
		let mut d = doc.clone();
		let p = self.plan(doc);
		if p.is_empty() {
			return d;
		}
		let base = doc.objects.stamp();
		let old = {
			let mut l = self.frames.lock();
			l.retain(|f| f.0 == base && Arc::ptr_eq(&f.1, &p));
			l.iter().position(|f| !f.2.shared()).map(|i| l.swap_remove(i).2)
		};
		let again = old.is_some();
		if let Some(o) = old {
			d.objects = o;
		}
		if !p.apply(&mut d, t) && again {
			// something has no value now and must be as it is in the document, not as it was a frame ago
			d = doc.clone();
			p.apply(&mut d, t);
		}
		let mut l = self.frames.lock();
		if l.len() < 3 {
			l.push((base, p, d.objects.clone()));
		}
		d
	}
	pub fn scene(&self, doc: &Document, o: &Options) -> EvalScene {
		self.evaluate(self.at(doc, o.time), o)
	}
	/// Evaluate a document whose animation is already applied.
	pub fn evaluate(&self, doc: Document, o: &Options) -> EvalScene {
		let world = World::new(&doc);
		let visible = visible_objects(&doc, o.render);
		let camera = if o.camera != Id::NONE { o.camera } else { camera_at(&doc, o.time) };
		let mut s = EvalScene { camera: lens(&doc, &world, camera, o.aspect), doc, time: o.time, world, instances: Vec::new(), lights: Vec::new(), errors: Vec::new() };
		// geometry of everything that can be seen, in parallel where nothing depends on anything
		let made: Vec<_> = visible.par_iter().map(|&(id, _)| self.geometry_of(&s.doc, &s.world, id, o, &mut Vec::new())).collect();
		// objects under one that repeats its children are seen on its vertices or faces only
		let repeats = |id: Id<Object>| s.doc.objects.get(id).is_some_and(|o| matches!(o.instance_kind, InstanceKind::Vertices | InstanceKind::Faces));
		let any = visible.iter().any(|v| repeats(v.0));
		let mut kids: FxHashMap<Id<Object>, Vec<usize>> = FxHashMap::default();
		let mut top = Vec::with_capacity(visible.len());
		for (i, &(id, _)) in visible.iter().enumerate() {
			if let Some(m) = made[i].as_ref().and_then(|e| e.error.clone()) {
				s.errors.push((id, m));
			}
			let up = |id: Id<Object>| s.doc.objects.get(id).map(|o| o.parent).filter(|p| *p != Id::NONE);
			match std::iter::successors(up(id), |p| up(*p)).take(if any { 64 } else { 0 }).find(|p| repeats(*p)) {
				Some(p) => kids.entry(p).or_default().push(i),
				None => top.push(i),
			}
		}
		let shown = Shown { doc: &s.doc, world: &s.world, o, visible: &visible, made: &made, kids };
		let (mut list, mut lights) = (Vec::new(), Vec::new());
		for i in top {
			let id = visible[i].0;
			self.show(&shown, i, id, s.world.matrix(id), 0, None, 0, &mut list, &mut lights);
		}
		s.instances = list;
		s.lights = lights;
		s
	}
	/// One object with everything that hangs on it.
	fn show(&self, s: &Shown, i: usize, root: Id<Object>, w: Mat4, copy: u64, way: Option<&Way>, depth: u32, list: &mut Vec<Instance>, lights: &mut Vec<LightInstance>) {
		let (id, e) = (s.visible[i].0, &s.made[i]);
		let obj = s.doc.objects.get(id).unwrap();
		if let Some(l) = obj.data_id::<Light>() {
			lights.push(LightInstance { object: id, light: l, matrix: w, random: number(s.doc, obj, root, way) });
		}
		if obj.instance_kind == InstanceKind::Collection {
			self.place_collection(s.doc, s.world, s.o, obj.instance_collection, w, (id, root), 1, copy, way, list, lights);
		}
		let Some(e) = e.as_ref().filter(|_| obj.data.is_none_or(|d| d.kind != DataKind::Armature)) else { return };
		let kids = s.kids.get(&id).map(|k| k.as_slice()).unwrap_or(&[]);
		if kids.is_empty() || if s.o.render { obj.show_instancer_render } else { obj.show_instancer_viewport } {
			self.place(s.doc, s.world, s.o, (id, root), e, w, (copy, way), None, 0, list);
		}
		// (nobody may look at the mesh for nothing: one that a graphics card moves would be worked out here, too)
		if kids.is_empty() || depth >= 8 {
			return;
		}
		let Some(m) = e.geo.mesh.as_ref() else { return };
		let spots: Vec<(Vec3, Mat3)> = if obj.instance_kind == InstanceKind::Faces {
			(0..m.faces())
				.map(|f| {
					let p: Vec<Vec3> = m.face_verts(f).iter().map(|&v| m.positions[v as usize]).collect();
					let n = r3d_core::newell(p.iter().copied());
					let z = n.normalize_or(Vec3::Z);
					let x = (p[1] - p[0]).reject_from_normalized(z).normalize_or(z.any_orthonormal_vector());
					let k = if obj.instance_scaled { (n.length() * 0.5).sqrt() * obj.instance_scale } else { 1.0 };
					(p.iter().sum::<Vec3>() / p.len() as f32, Mat3::from_cols(x, z.cross(x), z) * k)
				})
				.collect()
		} else {
			let n = if obj.instance_align { r3d_geom::normals::vertex_normals(m) } else { Vec::new() };
			let turn = |n: &Vec3| { let x = n.cross(Vec3::Z).normalize_or(Vec3::X); Mat3::from_cols(x, *n, x.cross(*n)) };
			m.positions.iter().enumerate().map(|(i, p)| (*p, n.get(i).map_or(Mat3::IDENTITY, turn))).collect()
		};
		let back = w * s.world.matrix(id).inverse();
		for &k in kids {
			// the child keeps its way from the middle of this object, and turns about its own middle
			let c = back * s.world.matrix(s.visible[k].0);
			let (at, own) = ((c.w_axis - w.w_axis).truncate(), Mat3::from_mat4(c));
			for (n, (p, q)) in spots.iter().enumerate() {
				let mut x = Mat4::from_mat3(own * *q);
				x.w_axis = (w.transform_point3(*p) + at).extend(1.0);
				self.show(s, k, root, x, copy.wrapping_mul(1_000_003).wrapping_add(n as u64 + 1), Some(&Way { id: n as u32, up: way }), depth + 1, list, lights);
			}
		}
	}
	fn place(&self, doc: &Document, world: &World, o: &Options, (id, root): (Id<Object>, Id<Object>), e: &Entry, w: Mat4, (copy, way): (u64, Option<&Way>), given: Option<Given>, depth: u32, out: &mut Vec<Instance>) {
		let obj = doc.objects.get(id).unwrap();
		let own = match &e.tri {
			Some(t) if t.skin.is_some() => t.src.materials.as_slice(),
			_ => e.geo.mesh.as_ref().map(|m| m.materials.as_slice()).unwrap_or(&[]),
		};
		let parts = e.tri.iter().map(|t| (t, own, &None)).chain(e.more.iter().map(|p| (&p.mesh, p.materials.as_slice(), &p.volume)));
		// a set of geometry that was placed counts its parts, an object does not
		let set = e.own && way.is_some();
		for (k, (t, own, volume)) in parts.enumerate() {
			let copy = if k == 0 && e.tri.is_some() { copy } else { copy ^ (k as u64 + 1) << 56 };
			let n = t.slots.iter().max().copied().unwrap_or(0) as usize + 1;
			let materials = (0..n).map(|i| doc.material_in(obj, i).or_else(|| own.get(i).copied().filter(|m| doc.materials.get(*m).is_some()))).collect();
			let part = Way { id: k as u32 + (e.tri.is_none() && e.geo.mesh.is_some()) as u32, up: way };
			let random = number(doc, obj, root, if set { Some(&part) } else { way });
			out.push(Instance { object: id, root, copy, mesh: t.clone(), matrix: w, materials, random, volume: volume.clone(), given: given.clone() });
		}
		if depth > 8 {
			return;
		}
		if e.tri.as_ref().is_some_and(|t| t.skin.is_some()) {
			return;
		}
		let l = &e.geo.instances;
		let parts = e.geo.mesh.is_some() as u32 + e.more.len() as u32;
		let level = way.filter(|_| set && parts > 0).map(|w| Way { id: parts, up: Some(w) });
		let way = level.as_ref().or(way);
		// what all copies of one thing share is looked up once
		let mut known: FxHashMap<(bool, usize), Option<(Id<Object>, Arc<Entry>)>> = FxHashMap::default();
		let key = |s: &Source| match s {
			Source::Object(x) => (true, x.idx as usize),
			Source::Geometry(g) => (false, Arc::as_ptr(g) as usize),
		};
		let mut last = None;
		for p in l {
			let k = key(&p.what);
			if last == Some(k) {
				continue;
			}
			last = Some(k);
			known.entry(k).or_insert_with(|| match &p.what {
				Source::Object(x) => self.geometry_of(doc, world, *x, o, &mut Vec::new()).map(|e| (*x, e)),
				Source::Geometry(g) => {
					let tri = g.mesh.as_ref().filter(|m| m.faces() > 0).map(|m| self.triangles(m));
					Some((id, Arc::new(Entry { made: e.made.clone(), placed: Vec::new(), geo: g.clone().into(), rest: None, tri, more: more(g, &[]), own: true, version: 0, error: None })))
				}
			});
		}
		let stored = &e.geo.instance_attrs;
		let some = |first: usize, l: &[Placed], out: &mut Vec<Instance>| {
			for (i, p) in l.iter().enumerate() {
				let c = copy.wrapping_mul(1_000_003).wrapping_add(p.id as u64 + 1 + (first + i) as u64);
				if let Some((x, e)) = &known[&key(&p.what)] {
					let g = if stored.is_empty() { given.clone() } else { Some(Given { list: stored.clone(), at: (first + i) as u32 }) };
					self.place(doc, world, o, (*x, root), e, w * p.matrix, (c, Some(&Way { id: p.id, up: way })), g, depth + 1, out);
				}
			}
		};
		const PART: usize = 8192;
		if l.len() <= PART {
			some(0, l, out);
		} else {
			let parts: Vec<Vec<Instance>> = l
				.par_chunks(PART)
				.enumerate()
				.map(|(k, l)| {
					let mut v = Vec::with_capacity(l.len());
					some(k * PART, l, &mut v);
					v
				})
				.collect();
			out.reserve(parts.iter().map(Vec::len).sum());
			parts.into_iter().for_each(|p| out.extend(p));
		}
	}
	fn place_collection(&self, doc: &Document, world: &World, o: &Options, c: Id<Collection>, at: Mat4, (by, root): (Id<Object>, Id<Object>), depth: u32, copy: u64, way: Option<&Way>, out: &mut Vec<Instance>, lights: &mut Vec<LightInstance>) {
		if depth > 8 {
			return;
		}
		let (mut seen, mut count) = (FxHashSet::default(), 0);
		for k in doc.collection_tree(c) {
			for &id in &doc.collections.get(k).unwrap().objects {
				let Some(obj) = doc.objects.get(id).filter(|_| id != by && seen.insert(id)) else { continue };
				let way = &Way { id: count, up: way };
				count += 1;
				if if o.render { obj.hide_render } else { obj.hide_viewport } {
					continue;
				}
				let w = at * world.matrix(id);
				let n = copy.wrapping_mul(31).wrapping_add(by.idx as u64 + 1);
				if let Some(l) = obj.data_id::<Light>() {
					lights.push(LightInstance { object: id, light: l, matrix: w, random: number(doc, obj, root, Some(way)) });
				}
				if obj.instance_kind == InstanceKind::Collection {
					self.place_collection(doc, world, o, obj.instance_collection, w, (id, root), depth + 1, n, Some(way), out, lights);
				}
				if obj.data.is_some_and(|d| d.kind != DataKind::Armature)
					&& let Some(e) = self.geometry_of(doc, world, id, o, &mut Vec::new())
				{
					self.place(doc, world, o, (id, root), &e, w, (n, Some(way)), None, 0, out);
				}
			}
		}
	}
	/// Geometry of one object after its modifiers, in object space.
	pub fn geometry(&self, doc: &Document, world: &World, id: Id<Object>, o: &Options) -> Option<Arc<Geometry>> {
		self.geometry_of(doc, world, id, o, &mut Vec::new()).map(|e| (*e.geo).clone())
	}
	/// Triangles of one object after its modifiers. The same `Arc` comes back while nothing has changed.
	pub fn mesh_at(&self, doc: &Document, world: &World, id: Id<Object>, o: &Options) -> Option<Arc<TriMesh>> {
		self.geometry_of(doc, world, id, o, &mut Vec::new())?.tri.clone()
	}
	/// Does it blur by the speeds of its corners? Particles and liquids do, whose corners are others in every frame.
	pub fn flies(&self, i: &Instance) -> bool {
		i.mesh.flies(VELOCITY)
	}
	/// What an instance of the picture at `o.time` looks like at another moment of the shutter.
	pub fn mesh_in_motion(&self, i: &Instance, m: &Moment, o: &Options) -> Option<Arc<TriMesh>> {
		if self.flies(i) {
			let k = (m.time - o.time) / m.doc.active_scene().fps.max(0.01);
			return i.mesh.flown(VELOCITY, k as f32).map(Arc::new);
		}
		self.mesh_at(&m.doc, &m.world, i.object, o)
	}
	pub fn triangles(&self, m: &Mesh) -> Arc<TriMesh> {
		self.triangles_from(m, None)
	}
	/// `old`: what the mesh was a moment ago. While somebody works on it, most of that can stay.
	fn triangles_from(&self, m: &Mesh, old: Option<&TriMesh>) -> Arc<TriMesh> {
		// arrays are shared, not copied, so their address tells whether anything can have changed
		let mut k = m.positions.key() ^ m.corner_verts.key().rotate_left(17);
		for (i, (n, a)) in m.attrs.iter().enumerate() {
			if !n.starts_with(".select") && !n.starts_with(".hide") {
				k ^= a.data.key().rotate_left(7 + i as u32 * 5).wrapping_mul(0x9e37_79b9);
			}
		}
		if let Some(t) = self.tris.lock().get(&k)
			&& t.src.positions.same(&m.positions)
			&& t.src.corner_verts.same(&m.corner_verts)
			&& t.src.attrs == m.attrs
		{
			return t.clone();
		}
		let t = Arc::new(old.and_then(|t| t.edited(m)).unwrap_or_else(|| TriMesh::new(m)));
		let mut c = self.tris.lock();
		// large meshes that nobody shows any more would fill the memory while one of them is edited
		if c.len() > 4096 || m.corners() > 100_000 {
			c.retain(|_, t| Arc::strong_count(t) > 1);
		}
		c.insert(k, t.clone());
		t
	}

	/// An armature as geometry: its skinning matrices as empty instances. So modifiers read a pose the way they read any
	/// other object, and what they made is kept until the pose changes.
	fn pose_of(&self, world: &World, id: Id<Object>, o: &Options) -> Option<Arc<Entry>> {
		let p = world.poses.get(&id)?;
		let mut c = self.cache.lock();
		if let Some(e) = c.get(&(id, o.render))
			&& e.geo.instances.len() == p.skin.len()
			&& e.geo.instances.iter().zip(&p.skin).all(|(a, b)| a.matrix == *b)
		{
			return Some(e.clone());
		}
		let instances = p.skin.iter().enumerate().map(|(i, m)| modifier::Placed { what: Source::Object(Id::NONE), matrix: *m, id: i as u32 }).collect();
		let made = Made { data: None, data_stamp: 0, extra: Vec::new(), modifiers: Vec::new(), render: o.render, time: 0.0, reads: Vec::new() };
		let version = 1 + self.version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let e = Arc::new(Entry { made, placed: Vec::new(), geo: Arc::new(Geometry { instances, ..Default::default() }).into(), rest: None, tri: None, more: Vec::new(), own: false, version, error: None });
		c.insert((id, o.render), e.clone());
		Some(e)
	}

	fn geometry_of(&self, doc: &Document, world: &World, id: Id<Object>, o: &Options, busy: &mut Vec<Id<Object>>) -> Option<Arc<Entry>> {
		let obj = doc.objects.get(id)?;
		let data = obj.data?;
		if data.kind == DataKind::Armature {
			return self.pose_of(world, id, o);
		}
		if busy.contains(&id) || !matches!(data.kind, DataKind::Mesh | DataKind::Curve | DataKind::Hair | DataKind::Volume | DataKind::Drawing | DataKind::Text | DataKind::Lattice) {
			return None;
		}
		let mut mods: Vec<Modifier> = obj.modifiers.iter().filter(|m| if o.render { m.show_render } else { m.show_viewport }).cloned().collect();
		if let Some(l) = live()
			&& mods.iter().any(|m| defs::def(DefKind::Modifier, &m.kind).is_some_and(|d| d.category == PHYSICS))
		{
			let on = obj.modifiers.iter().enumerate().filter(|(_, m)| if o.render { m.show_render } else { m.show_viewport }).map(|x| x.0);
			for (m, index) in mods.iter_mut().zip(on) {
				if let Some(k) = (l.state)(&StateCtx { eval: self, doc, world, object: id, index, options: o }) {
					m.params.insert(STATE.into(), Value::Int(k));
				}
			}
		}
		if !mods.iter().any(|m| defs::def(DefKind::Modifier, &m.kind).is_some()) {
			mods.clear();
		}
		let mut shape: Vec<Value> = obj.data_id::<Mesh>().and_then(|m| doc.meshes.get(m)).filter(|m| !m.shape_keys.is_empty()).map(shape_state).unwrap_or_default();
		let time_matters = mods.iter().fold(false, |t, m| match WATCH.read().get(&m.kind) {
			Some(f) => {
				let (sum, time) = f(doc, m);
				shape.push(Value::Int(sum as i64));
				t | time
			}
			None => t | defs::def(DefKind::Modifier, &m.kind).is_some_and(|d| d.category == "simulate" || d.category == "nodes"),
		}) || timed(data.kind);
		// data that changes with time may also read anything in the document (a pose, a live number); its converter knows
		// (rotated: after an edit of this very data both stamps are the same number)
		let data_stamp = stamp_of(doc, data) ^ if timed(data.kind) { (doc.stamp() as usize).rotate_left(21) } else { 0 };
		let made = Made { data: Some(data), data_stamp, extra: shape, modifiers: mods, render: o.render, time: if time_matters { o.time } else { 0.0 }, reads: Vec::new() };
		let old = self.cache.lock().get(&(id, o.render)).cloned();
		let mut rest = None;
		if let Some(e) = &old {
			let same = Made { reads: Vec::new(), ..e.made.clone() } == made;
			busy.push(id);
			let mut still = |(reads, placed): (usize, usize)| {
				e.placed[..placed].iter().all(|(x, m)| (r3d_core::invertible(world.matrix(id)).inverse() * world.matrix(*x)).abs_diff_eq(*m, 1e-6))
					&& e.made.reads[..reads].iter().all(|(x, v)| self.geometry_of(doc, world, *x, o, busy).map(|e| e.version).unwrap_or(0) == *v)
			};
			let fresh = same && still((e.made.reads.len(), e.placed.len()));
			rest = e.rest.clone().filter(|r| !fresh && same && still(r.seen));
			busy.pop();
			if fresh {
				return Some(e.clone());
			}
		}
		busy.push(id);
		let reads = RefCell::new(Vec::new());
		let placed = RefCell::new(Vec::new());
		let inner = RefCell::new(&mut *busy);
		let inv = r3d_core::invertible(world.matrix(id)).inverse();
		let see = |x: Id<Object>| {
			let m = world.matrix(x);
			if x != id && !placed.borrow().iter().any(|p: &(Id<Object>, Mat4)| p.0 == x) {
				placed.borrow_mut().push((x, inv * m));
			}
			m
		};
		let geo_of = |x: Id<Object>| {
			let e = self.geometry_of(doc, world, x, o, &mut inner.borrow_mut());
			reads.borrow_mut().push((x, e.as_ref().map(|e| e.version).unwrap_or(0)));
			e.map(|e| (*e.geo).clone())
		};
		// the last one is started with what the others made last time, when nothing has changed for them
		let last = made.modifiers.iter().rposition(|m| defs::def(DefKind::Modifier, &m.kind).is_some()).and_then(|k| Some((k, modifier::late(&made.modifiers[k].kind)?)));
		let (mut g, mut error, first) = match (&rest, last, &old) {
			(Some(r), Some((k, _)), Some(e)) => {
				reads.borrow_mut().extend(&e.made.reads[..r.seen.0]);
				placed.borrow_mut().extend(&e.placed[..r.seen.1]);
				(Geometry::clone(&r.geo), r.error.clone(), k)
			}
			_ => (base_geometry(doc, data, o), None, 0),
		};
		let mut skin = None;
		let more_wrong = |old: Option<String>, e: String| Some(old.map_or(e.clone(), |o| format!("{o}\n{e}")));
		for (k, m) in made.modifiers.iter().enumerate().skip(first) {
			let Some(def) = defs::def(DefKind::Modifier, &m.kind) else { continue };
			let c = ModCtx { doc, object: id, time: o.time, render: o.render, params: &m.params, def, world: &see, geometry: &geo_of };
			if let Some((_, late)) = last.filter(|l| l.0 == k) {
				let r = rest.take().unwrap_or_else(|| Rest { geo: Arc::new(g.clone()), seen: (reads.borrow().len(), placed.borrow().len()), error: error.clone() });
				let bare = data.kind == DataKind::Mesh && g.instances.is_empty() && g.hair.is_none() && g.points.is_none() && g.volume.is_none();
				if self.card.load(std::sync::atomic::Ordering::Relaxed) && bare && let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0) {
					skin = late(&c, m, old.as_ref().and_then(|e| e.tri.as_ref()?.skin.as_ref()));
				}
				rest = Some(r);
				if skin.is_some() {
					break;
				}
			}
			// a modifier that fails is skipped; the object stays visible and the panel shows why
			let backup = g.clone();
			match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| modifier::run(&m.kind, &c, g))) {
				Ok(Ok(x)) => g = x,
				Ok(Err(e)) => {
					// the message begins with the kind of modifier, which mostly is its name too
					let t = format!("{e:#}").replace('\n', " ");
					let named = t.strip_prefix(m.name.as_str()).is_some_and(|r| r.starts_with(':'));
					error = more_wrong(error, if named { t } else { format!("{}: {t}", m.name) });
					g = backup;
				}
				Err(_) => {
					error = more_wrong(error, format!("{}: internal error", m.name));
					g = backup;
				}
			}
		}
		busy.pop();
		let version = 1 + self.version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let (made, placed) = (Made { reads: reads.into_inner(), ..made }, placed.into_inner());
		if let Some(s) = skin {
			let still = g.mesh.as_ref().unwrap();
			let old = old.as_ref().and_then(|e| e.tri.as_ref()).filter(|t| t.skin.is_some() && t.src.corner_verts.same(&still.corner_verts) && t.src.positions.same(&still.positions) && t.src.attrs == still.attrs);
			let tri = Arc::new(old.cloned().unwrap_or_else(|| self.triangles_from(still, None)).posed(s));
			let t = tri.clone();
			let geo = Later::new(move || Arc::new(Geometry { mesh: Some(t.whole().into_owned()), ..Default::default() }));
			let e = Arc::new(Entry { made, placed, geo, rest, tri: Some(tri), more: Vec::new(), own: false, version, error });
			self.cache.lock().insert((id, o.render), e.clone());
			return Some(e);
		}
		let tri = g.mesh.as_ref().filter(|m| m.faces() > 0).map(|m| {
			// moving vertices of the same mesh: keep the topology, so the graphics card can refit instead of rebuild
			match old.as_ref().and_then(|e| e.tri.as_ref()).filter(|_| !made.modifiers.is_empty() || !made.extra.is_empty()).and_then(|t| t.moved(m)) {
				Some(t) => Arc::new(t),
				// bent by its modifiers or keys: cut like the mesh it is made from
				None if let Some(rest) = obj.data_id::<Mesh>().and_then(|r| doc.meshes.get(r)).filter(|r| r.corner_verts.same(&m.corner_verts) && !r.positions.same(&m.positions)) => Arc::new(TriMesh::bent(m, rest)),
				None => self.triangles_from(m, old.as_ref().and_then(|e| e.tri.as_deref())),
			}
		});
		let e = Arc::new(Entry { made, placed, more: more(&g, old.as_ref().map_or(&[], |e| &e.more)), geo: Arc::new(g).into(), rest, tri, own: false, version, error });
		self.cache.lock().insert((id, o.render), e.clone());
		Some(e)
	}

	/// Transforms, lenses and lights at many moments: what motion blur needs. Geometry is not evaluated.
	pub fn motion(&self, doc: &Document, times: &[f64], o: &Options) -> Vec<Moment> {
		let plan = self.plan(doc);
		let cam = if o.camera != Id::NONE { o.camera } else { camera_at(doc, o.time) };
		times
			.par_iter()
			.map(|&t| {
				let mut d = doc.clone();
				plan.apply(&mut d, t);
				if let Some(l) = live() {
					(l.at)(self, doc, &mut d, t);
				}
				let world = World::new(&d);
				let camera = lens(&d, &world, cam, o.aspect);
				Moment { time: t, doc: d, world, camera }
			})
			.collect()
	}
	pub fn clear(&self) {
		self.cache.lock().clear();
		self.tris.lock().clear();
	}
}
pub struct Moment {
	pub time: f64,
	pub doc: Document,
	pub world: World,
	pub camera: Option<Lens>,
}

/// The way to a copy: its number on every level, from the inside out.
struct Way<'a> {
	id: u32,
	up: Option<&'a Way<'a>>,
}
impl Way<'_> {
	fn steps(&self) -> impl Iterator<Item = u32> {
		std::iter::successors(Some(self), |w| w.up).map(|w| w.id)
	}
}
/// Random number of a thing that is placed by `root`.
fn number(doc: &Document, obj: &Object, root: Id<Object>, way: Option<&Way>) -> f32 {
	match way {
		Some(w) => random::of_copy(&obj.name, &doc.objects.get(root).unwrap_or(obj).name, w.steps()),
		None => random::of_object(&obj.name),
	}
}
/// Address of the shared datablock: the same as long as nobody wrote to it.
fn stamp_of(doc: &Document, r: DataRef) -> usize {
	// shape key values are compared on their own, and they are what animation writes; so look at the arrays
	if let Some(m) = r.id::<Mesh>().and_then(|m| doc.meshes.get(m)) {
		let mut k = m.positions.key() ^ m.corner_verts.key().rotate_left(13) ^ m.edges.key().rotate_left(29) ^ m.materials.len();
		for (i, a) in m.attrs.values().enumerate() {
			k ^= a.data.key().rotate_left(3 + i as u32 * 7);
		}
		for s in &m.shape_keys {
			k = k.rotate_left(5) ^ s.positions.key();
		}
		return k;
	}
	let mut k = doc.stamp_of(r);
	// the profile, the taper and the letters of a curve are data of their own
	if let Some(c) = r.id::<r3d_core::Curve>().and_then(|c| doc.curves.get(c)) {
		for o in [c.bevel_object, c.taper_object] {
			if let Some(d) = doc.objects.get(o).and_then(|o| o.data) {
				k = k.rotate_left(11) ^ doc.stamp_of(d);
			}
		}
		k = k.rotate_left(11) ^ doc.fonts.slot(c.text.font).map_or(0, |s| s.stamp);
	}
	k as usize
}

/// What a modifier reads beside its settings and the objects it asks for: a number that changes with it, and whether the
/// frame matters.
pub type Watch = fn(&Document, &Modifier) -> (u64, bool);
static WATCH: std::sync::LazyLock<parking_lot::RwLock<FxHashMap<String, Watch>>> = std::sync::LazyLock::new(Default::default);
pub fn register_watch(modifier: &str, f: Watch) {
	WATCH.write().insert(modifier.into(), f);
}
pub fn watch(doc: &Document, m: &Modifier) -> Option<(u64, bool)> {
	let f = *WATCH.read().get(&m.kind)?;
	Some(f(doc, m))
}

type Convert = fn(&Document, DataRef) -> Option<Geometry>;
static CONVERT: parking_lot::RwLock<Vec<(DataKind, Convert)>> = parking_lot::RwLock::new(Vec::new());
/// How curves, text, drawings and hair become geometry. Later entries win.
pub fn register_converter(k: DataKind, f: Convert) {
	CONVERT.write().push((k, f));
}
type ConvertAt = fn(&Document, DataRef, &Options) -> Option<Geometry>;
static CONVERT_AT: parking_lot::RwLock<Vec<(DataKind, ConvertAt)>> = parking_lot::RwLock::new(Vec::new());
/// The same for data that looks different from frame to frame. It is asked again for every time, so it has to remember
/// what it made and hand out the same arrays while nothing changed.
pub fn register_converter_at(k: DataKind, f: ConvertAt) {
	CONVERT_AT.write().push((k, f));
}
fn timed(k: DataKind) -> bool {
	CONVERT_AT.read().iter().any(|c| c.0 == k)
}
fn base_geometry(doc: &Document, r: DataRef, o: &Options) -> Geometry {
	let at = CONVERT_AT.read().iter().rev().find(|c| c.0 == r.kind).map(|c| c.1);
	if let Some(g) = at.and_then(|f| f(doc, r, o)) {
		return g;
	}
	if let Some(f) = CONVERT.read().iter().rev().find(|c| c.0 == r.kind).map(|c| c.1)
		&& let Some(g) = f(doc, r)
	{
		return g;
	}
	let mut g = Geometry::default();
	match r.kind {
		DataKind::Mesh => {
			g.mesh = r.id().and_then(|m| doc.meshes.get(m)).map(|m| {
				let mut m = m.clone();
				shape_keys(&mut m);
				m
			})
		}
		DataKind::Curve => return r3d_geom::curve::geometry(doc, r).unwrap_or_default(),
		DataKind::Hair => g.hair = r.id().and_then(|m| doc.hairs.get(m)).cloned(),
		DataKind::Volume => g.volume = r.id().and_then(|m| doc.volumes.get(m)).cloned(),
		_ => {}
	}
	g
}
/// What the blend of the shape keys depends on besides their arrays.
fn shape_state(m: &Mesh) -> Vec<Value> {
	let mut v = vec![Value::Bool(m.shape_absolute), Value::Float(if m.shape_absolute { m.shape_time as f64 } else { 0.0 })];
	for k in &m.shape_keys {
		v.push(Value::Float(if m.shape_absolute { k.frame as f64 } else if k.mute { 0.0 } else { k.value as f64 }));
		if !k.relative_to.is_empty() || !k.vertex_group.is_empty() {
			v.push(Value::Str(format!("{}/{}", k.relative_to, k.vertex_group)));
		}
	}
	v
}
/// Blend the shape keys into the positions. The first key is the basis; absolute keys follow one another in time.
pub fn shape_keys(m: &mut Mesh) {
	let keys = m.shape_keys.clone();
	let Some(first) = keys.first() else { return };
	// position = first + sum of (key - base) * weight
	let mut add: Vec<(&[glam::Vec3], &[glam::Vec3], f32, Option<r3d_core::Buf<f32>>)> = Vec::new();
	let mut start = first;
	if m.shape_absolute {
		let mut l: Vec<_> = keys.iter().filter(|k| !k.mute).collect();
		l.sort_by(|a, b| a.frame.total_cmp(&b.frame));
		let i = l.partition_point(|k| k.frame <= m.shape_time);
		start = l.get(i.saturating_sub(1)).copied().unwrap_or(first);
		if let Some(b) = l.get(i).filter(|_| i > 0) {
			add.push((&b.positions, &start.positions, (m.shape_time - start.frame) / (b.frame - start.frame), None));
		}
	} else {
		for k in keys[1..].iter().filter(|k| !k.mute && k.value != 0.0) {
			let base = keys.iter().find(|b| b.name == k.relative_to).unwrap_or(first);
			if !k.positions.same(&base.positions) {
				add.push((&k.positions, &base.positions, k.value, m.group(&k.vertex_group).cloned()));
			}
		}
	}
	add.retain(|a| a.0.len() == start.positions.len() && a.1.len() == a.0.len());
	if add.is_empty() {
		m.positions = start.positions.clone();
	} else {
		let mut p = start.positions.to_vec();
		p.par_chunks_mut(8192).enumerate().for_each(|(c, out)| {
			let at = c * 8192;
			for (k, b, w, g) in &add {
				let (k, b) = (&k[at..at + out.len()], &b[at..at + out.len()]);
				for (i, o) in out.iter_mut().enumerate() {
					*o += (k[i] - b[i]) * g.as_ref().map_or(*w, |g| w * g[at + i]);
				}
			}
		});
		m.positions = p.into();
	}
	if !add.is_empty() || !start.positions.same(&first.positions) {
		m.attrs.remove(r3d_core::attr::NORMAL);
	}
}

/// Objects of the scene that show, with the collection setting taken into account.
pub fn visible_objects(doc: &Document, render: bool) -> Vec<(Id<Object>, Id<Collection>)> {
	let mut out = Vec::new();
	let mut seen = FxHashSet::default();
	let mut stack = vec![doc.active_scene().collection];
	while let Some(c) = stack.pop() {
		let Some(x) = doc.collections.get(c) else { continue };
		if if render { x.hide_render } else { x.hide_viewport } {
			continue;
		}
		stack.extend(x.children.iter().rev());
		for &o in &x.objects {
			if let Some(y) = doc.objects.get(o)
				&& !(if render { y.hide_render } else { y.hide_viewport })
				&& seen.insert(o)
			{
				out.push((o, c));
			}
		}
	}
	out
}
/// The scene camera, or the one a marker switched to.
pub fn camera_at(doc: &Document, t: f64) -> Id<Object> {
	let s = doc.active_scene();
	let m = s.markers.iter().filter(|m| m.camera != Id::NONE && m.frame <= t).max_by(|a, b| a.frame.total_cmp(&b.frame));
	m.map(|m| m.camera).filter(|c| doc.objects.get(*c).is_some()).unwrap_or(s.camera)
}
pub fn lens(doc: &Document, world: &World, cam: Id<Object>, aspect: f32) -> Option<Lens> {
	let c = doc.objects.get(cam)?.data_id::<Camera>().and_then(|c| doc.cameras.get(c))?;
	let w = world.matrix(cam);
	let focus = doc.objects.get(c.dof.object).map(|_| {
		let p = world.matrix(c.dof.object).w_axis.truncate();
		-(w.inverse().transform_point3(p).z)
	});
	Some(c.lens_at(w, aspect, focus))
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::ShapeKey;
	#[test]
	fn children_on_faces_stand_as_in_the_reference() {
		let mut d = Document::new();
		let quad = [[-1.157221, -0.973462, -0.078027], [0.062352, -0.924568, -0.260683], [0.201877, -0.014188, 0.083441], [-1.159401, 0.297387, -0.017842]].map(Vec3::from).to_vec();
		let m = d.add(Mesh::from_faces("Quad", quad, &[vec![0, 1, 2, 3]]));
		let mut p = Object { location: Vec3::new(1.0, 2.0, 3.0), rotation_euler: Vec3::new(0.3, 0.4, 0.5), scale: Vec3::new(1.0, 1.5, 0.8), ..Object::new("Host", Some(m.into())) };
		(p.instance_kind, p.instance_scaled, p.instance_scale, p.show_instancer_viewport) = (InstanceKind::Faces, true, 1.7, false);
		let p = d.spawn(p, None);
		let m = d.add(r3d_geom::prim::cube(0.1));
		d.spawn(Object { location: Vec3::new(0.2, 0.1, 0.4), rotation_euler: Vec3::new(0.1, 0.7, 0.2), scale: Vec3::new(1.0, 2.0, 1.0), parent: p, parent_inverse: Mat4::from_translation(Vec3::new(0.05, 0.0, 0.1)), ..Object::new("Child", Some(m.into())) }, None);
		let s = Evaluator::new().scene(&d, &Options { time: 1.0, render: false, aspect: 1.0, camera: Id::NONE });
		assert_eq!(s.instances.len(), 1, "the host is hidden, the child is seen on its face only");
		let want = Mat4::from_cols_array(&[0.526858, -2.155010, 2.053034, 1.111673, 1.242619, 5.143241, -0.371818, 1.448779, -1.371039, 2.171334, 0.194756, 3.282361, 0.000000, 0.000000, 0.000000, 1.000000]).transpose();
		assert!(s.instances[0].matrix.abs_diff_eq(want, 1e-4), "{} instead of {want}", s.instances[0].matrix);
		// two vertices more than faces, and the host as well
		let o = d.get_mut(p).unwrap();
		(o.instance_kind, o.show_instancer_viewport) = (InstanceKind::Vertices, true);
		assert_eq!(Evaluator::new().scene(&d, &Options { time: 1.0, render: false, aspect: 1.0, camera: Id::NONE }).instances.len(), 5);
	}
	#[test]
	fn shape_keys_add_up_or_follow_one_another() {
		let mut m = Mesh { positions: vec![Vec3::ZERO; 3].into(), ..Default::default() };
		let key = |n: &str, v: Vec3, value: f32, frame: f32| ShapeKey { name: n.into(), value, frame, positions: vec![v; 3].into(), ..Default::default() };
		m.shape_keys = vec![key("Basis", Vec3::ZERO, 0.0, 0.0), key("A", Vec3::X, 0.5, 10.0), key("B", Vec3::X + Vec3::Y, 1.0, 20.0)];
		m.shape_keys[2].relative_to = "A".into();
		let mut a = m.clone();
		shape_keys(&mut a);
		assert_eq!(a.positions[0], Vec3::new(0.5, 1.0, 0.0));
		(m.shape_absolute, m.shape_time) = (true, 15.0);
		let mut a = m.clone();
		shape_keys(&mut a);
		assert_eq!(a.positions[0], Vec3::new(1.0, 0.5, 0.0));
		m.shape_time = 99.0;
		shape_keys(&mut m);
		assert_eq!(m.positions[0], Vec3::new(1.0, 1.0, 0.0));
	}
}
