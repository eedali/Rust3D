//! World matrices: parents, bones and constraints, each object after those it depends on.
use glam::{Mat4, Vec3};
use parking_lot::RwLock;
use r3d_core::{Constraint, DataKind, Document, Id, Object, Value};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock};

/// Final matrices of all objects at one instant.
#[derive(Clone, Default)]
pub struct World {
	m: Vec<Mat4>,
	pub poses: FxHashMap<Id<Object>, Pose>,
}
/// A solved armature. All matrices are in armature space.
#[derive(Clone, Default)]
pub struct Pose {
	/// bone name to its place in `bones`, which is the order of the armature
	pub index: Arc<FxHashMap<String, u32>>,
	pub bones: Vec<Mat4>,
	/// what takes a vertex from rest to pose: one matrix per bone, one per joint of a bendy bone
	pub skin: Vec<Mat4>,
	/// where the matrices of a bone start in `skin`, and their number at the end
	pub first: Arc<Vec<u32>>,
}
impl Pose {
	pub fn get(&self, bone: &str) -> Option<&Mat4> {
		self.bones.get(*self.index.get(bone)? as usize)
	}
	/// `skin` as three rows of four numbers each: what a skinning shader reads.
	pub fn rows(&self) -> Vec<[[f32; 4]; 3]> {
		self.skin.iter().map(|m| { let r = m.transpose(); [r.x_axis.into(), r.y_axis.into(), r.z_axis.into()] }).collect()
	}
}
pub struct ConstraintCtx<'a> {
	pub doc: &'a Document,
	pub world: &'a World,
	pub owner: Id<Object>,
	pub con: &'a Constraint,
	/// matrix of the target (or of its bone)
	pub target: Mat4,
	pub parent: Mat4,
}
pub type ConstraintFn = fn(&ConstraintCtx, Mat4) -> Mat4;
static FNS: LazyLock<RwLock<FxHashMap<String, ConstraintFn>>> = LazyLock::new(Default::default);
/// Give a constraint kind its meaning.
pub fn register_constraint(kind: &str, f: ConstraintFn) {
	FNS.write().insert(kind.into(), f);
}
pub type PoseFn = fn(&Document, &World, Id<Object>) -> Pose;
static POSE: RwLock<Option<PoseFn>> = RwLock::new(None);
/// How an armature object gets its pose.
pub fn register_pose(f: PoseFn) {
	*POSE.write() = Some(f);
}

const NEW: u8 = 0;
const BUSY: u8 = 1;
/// the matrix is there, the bones are not
const LATE: u8 = 2;
const DONE: u8 = 3;
fn is_armature(o: &Object) -> bool {
	o.data.is_some_and(|d| d.kind == DataKind::Armature)
}

impl World {
	pub fn matrix(&self, id: Id<Object>) -> Mat4 {
		self.m.get(id.idx as usize).copied().unwrap_or(Mat4::IDENTITY)
	}
	pub fn new(doc: &Document) -> World {
		let n = doc.objects.capacity();
		let mut w = World { m: vec![Mat4::IDENTITY; n], poses: FxHashMap::default() };
		let mut state = vec![NEW; n];
		// own transforms first, on all cores; most objects depend on nothing else
		let list: Vec<(Id<Object>, &Object)> = doc.objects.iter().collect();
		let basis: Vec<Mat4> = list.par_iter().with_min_len(256).map(|x| x.1.basis()).collect();
		for ((id, o), m) in list.iter().zip(basis) {
			let i = id.idx as usize;
			if let Some(m) = doc.live.placed.as_ref().and_then(|p| p.get(id)) {
				w.m[i] = *m;
				state[i] = if is_armature(o) { LATE } else { DONE };
				continue;
			}
			w.m[i] = m;
			if o.parent == Id::NONE && o.constraints.is_empty() && !is_armature(o) {
				state[i] = DONE;
			}
		}
		for (id, _) in &list {
			w.solve(doc, *id, &mut state, 0);
		}
		// armatures nobody waited for, all at once
		if let Some(f) = *POSE.read() {
			let late: Vec<Id<Object>> = list.iter().map(|x| x.0).filter(|i| state[i.idx as usize] == LATE).collect();
			let done: Vec<Pose> = late.par_iter().with_max_len(1).map(|id| f(doc, &w, *id)).collect();
			w.poses.extend(late.into_iter().zip(done));
		}
		w
	}
	fn solve(&mut self, doc: &Document, id: Id<Object>, state: &mut [u8], depth: u32) {
		let i = id.idx as usize;
		// a circle of parents and constraints is cut where it closes
		if i >= state.len() || state[i] != NEW || depth > 2000 {
			return;
		}
		let Some(o) = doc.objects.get(id) else { return };
		state[i] = BUSY;
		let mut parent = Mat4::IDENTITY;
		if o.parent != Id::NONE && doc.objects.get(o.parent).is_some() {
			self.solve(doc, o.parent, state, depth + 1);
			parent = self.matrix(o.parent);
			if !o.parent_bone.is_empty() {
				self.pose(doc, o.parent, state);
				if let Some(b) = self.poses.get(&o.parent).and_then(|p| p.get(&o.parent_bone)) {
					parent *= *b;
				}
			}
			parent *= o.parent_inverse;
		}
		let mut m = parent * self.m[i];
		self.m[i] = m;
		for c in o.constraints.iter().filter(|c| !c.mute && c.influence > 0.0) {
			self.targets(doc, c, state, depth);
			m = self.constrain(doc, id, c, m, parent);
		}
		self.m[i] = m;
		state[i] = DONE;
		if is_armature(o) {
			state[i] = BUSY;
			for c in o.pose.values().flat_map(|p| &p.constraints) {
				self.targets(doc, c, state, depth);
			}
			state[i] = LATE;
		}
	}
	fn targets(&mut self, doc: &Document, c: &Constraint, state: &mut [u8], depth: u32) {
		for t in targets(c) {
			self.solve(doc, t, state, depth + 1);
			self.pose(doc, t, state);
		}
	}
	/// Somebody needs the bones of an armature that was put off.
	fn pose(&mut self, doc: &Document, id: Id<Object>, state: &mut [u8]) {
		if state.get(id.idx as usize) == Some(&LATE)
			&& let Some(f) = *POSE.read()
		{
			let p = f(doc, self, id);
			self.poses.insert(id, p);
			state[id.idx as usize] = DONE;
		}
	}
	pub fn constrain(&self, doc: &Document, owner: Id<Object>, c: &Constraint, m: Mat4, parent: Mat4) -> Mat4 {
		let Some(f) = FNS.read().get(&c.kind).copied() else { return m };
		let mut target = self.matrix(c.target);
		if !c.subtarget.is_empty()
			&& let Some(b) = self.poses.get(&c.target).and_then(|p| p.get(&c.subtarget))
		{
			target *= *b;
		}
		let r = f(&ConstraintCtx { doc, world: self, owner, con: c, target, parent }, m);
		if !r.is_finite() {
			return m;
		}
		if c.influence >= 1.0 { r } else { blend(m, r, c.influence) }
	}
}
/// Every object a constraint reads.
pub fn targets(c: &Constraint) -> impl Iterator<Item = Id<Object>> + '_ {
	std::iter::once(c.target).filter(|t| *t != Id::NONE).chain(c.params.values().filter_map(|v| match v {
		Value::Ref(r) => r.id::<Object>(),
		_ => None,
	}))
}
/// Part of the way from one transform to another.
pub fn blend(a: Mat4, b: Mat4, t: f32) -> Mat4 {
	let (sa, ra, ta) = r3d_core::decompose(a);
	let (sb, rb, tb) = r3d_core::decompose(b);
	let q = glam::Quat::from_mat3(&ra).slerp(glam::Quat::from_mat3(&rb), t);
	Mat4::from_scale_rotation_translation(Vec3::lerp(sa, sb, t), q, ta.lerp(tb, t))
}
