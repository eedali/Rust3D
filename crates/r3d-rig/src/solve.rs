//! The pose of an armature: forward kinematics, constraints of bones, chains that reach for a target, bendy bones.
use crate::bones::{Bendy, NONE, Rig, rig_of};
use crate::constraint::{self, Ctx, Side, arc};
use crate::ik::{self, End, Joint, Pole};
use crate::path::Path;
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use parking_lot::Mutex;
use r3d_core::{Armature, Constraint, Document, Id, Object, PoseBone, Value, decompose};
use r3d_eval::{Pose, World};
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

/// Channels of every bone, in the order of the armature.
pub fn channels<'a>(o: &'a Object, rig: &Rig) -> Vec<Option<&'a PoseBone>> {
	let mut out = vec![None; rig.len()];
	let mut j = 0;
	for (name, p) in &o.pose {
		while j < rig.len() && rig.names[rig.by_name[j] as usize] < *name {
			j += 1;
		}
		if j < rig.len() && rig.names[rig.by_name[j] as usize] == *name {
			out[rig.by_name[j] as usize] = Some(p);
		}
	}
	out
}
/// A bone under its parent, with its own channels.
pub fn forward(rig: &Rig, pose: &[Mat4], i: usize, ch: Option<&PoseBone>) -> Mat4 {
	let p = rig.parent[i];
	if rig.flags[i].simple {
		let base = if p == NONE { rig.rest[i] } else { pose[p as usize] * rig.local[i] };
		return ch.map_or(base, |c| base * c.matrix());
	}
	let m = rig.mount(pose, i);
	ch.map_or_else(|| m.matrix(), |c| m.put(c.matrix()))
}
/// The channels that put a bone at `m` (armature space).
pub fn inverse(rig: &Rig, pose: &[Mat4], i: usize, m: Mat4) -> Mat4 {
	rig.mount(pose, i).take(m)
}

struct Chain {
	/// bone with the constraint, and its place in the stack
	owner: u32,
	con: usize,
	bones: Vec<u32>,
	/// first of them that no other chain has
	own: usize,
	/// solved bones outside of the chain that hang on it: the bone, and what it hangs on
	carry: Vec<(u32, u32)>,
}
enum Step {
	Bone(u32),
	/// a chain, or several that share bones
	Chains(Vec<Chain>),
}
struct Program {
	steps: Vec<Step>,
}
fn is_chain(c: &Constraint) -> bool {
	!c.mute && matches!(c.kind.as_str(), "ik" | "spline_ik")
}
fn param<'a>(c: &'a Constraint, n: &str) -> Option<&'a Value> {
	c.params.get(n)
}
fn structure(ch: &[Option<&PoseBone>]) -> u64 {
	let mut h = FxHasher::default();
	for (i, c) in ch.iter().enumerate() {
		for c in c.iter().flat_map(|c| &c.constraints) {
			(i, c.mute, c.target.idx, &c.kind, &c.subtarget).hash(&mut h);
			for (k, v) in &c.params {
				match v {
					Value::Str(s) => (k, s).hash(&mut h),
					Value::Int(s) => (k, s).hash(&mut h),
					Value::Bool(s) => (k, s).hash(&mut h),
					Value::Ref(s) => (k, s).hash(&mut h),
					_ => {}
				}
			}
		}
	}
	h.finish()
}
impl Program {
	fn new(rig: &Rig, me: Id<Object>, ch: &[Option<&PoseBone>]) -> Program {
		let n = rig.len();
		let cons = |i: usize| ch[i].map(|c| c.constraints.as_slice()).unwrap_or(&[]);
		// the chains, and which of them share bones
		let mut chains = Vec::new();
		for i in 0..n {
			for (k, c) in cons(i).iter().enumerate().filter(|c| is_chain(c.1)) {
				let count = param(c, "chain_count").and_then(Value::as_i64).unwrap_or(if c.kind == "ik" { 0 } else { 1 }).max(0) as usize;
				let tail = param(c, "use_tail").and_then(Value::as_bool).unwrap_or(true);
				let tip = if c.kind == "ik" && !tail { rig.parent[i] } else { i as u32 };
				if tip != NONE {
					chains.push(Chain { owner: i as u32, con: k, bones: rig.chain(tip as usize, count), own: 0, carry: Vec::new() });
				}
			}
		}
		chains.sort_by_key(|c| rig.depth[*c.bones.last().unwrap() as usize]);
		let mut group = vec![NONE; n];
		let mut groups: Vec<Vec<Chain>> = Vec::new();
		for c in chains {
			let mut met: Vec<u32> = c.bones.iter().map(|b| group[*b as usize]).filter(|g| *g != NONE).collect();
			met.sort();
			met.dedup();
			let g = *met.first().unwrap_or(&(groups.len() as u32));
			if met.is_empty() {
				groups.push(Vec::new());
			}
			for o in met.iter().skip(1) {
				let l = std::mem::take(&mut groups[*o as usize]);
				groups[g as usize].extend(l);
				group.iter_mut().filter(|x| **x == *o).for_each(|x| *x = g);
			}
			c.bones.iter().for_each(|b| group[*b as usize] = g);
			groups[g as usize].push(c);
		}
		for (g, list) in groups.iter_mut().enumerate() {
			let shared: Vec<Vec<u32>> = list.iter().map(|c| c.bones.clone()).collect();
			for (k, c) in list.iter_mut().enumerate() {
				c.own = (0..c.bones.len()).rev().take_while(|i| !shared.iter().enumerate().any(|(j, l)| j != k && l.contains(&c.bones[*i]))).last().unwrap_or(c.bones.len());
				for b in rig.order.iter().filter(|b| group[**b as usize] == g as u32 && !c.bones.contains(b)) {
					let p = rig.parent[*b as usize];
					if p != NONE && (c.bones.contains(&p) || c.carry.iter().any(|x| x.0 == p)) {
						c.carry.push((*b, p));
					}
				}
			}
		}
		// what has to be there first
		let last = |b: u32| if group[b as usize] != NONE { n as u32 + group[b as usize] } else { b };
		let reads = |c: &Constraint, out: &mut Vec<u32>| {
			let own = c.target == me || c.params.values().any(|v| matches!(v, Value::Ref(r) if r.id::<Object>() == Some(me)));
			if own {
				let names = c.params.values().filter_map(Value::as_str).chain(std::iter::once(c.subtarget.as_str()));
				out.extend(names.filter(|s| !s.is_empty()).filter_map(|s| rig.bone(s)).map(|b| last(b as u32)));
			}
		};
		let mut needs: Vec<Vec<u32>> = Vec::with_capacity(n + groups.len());
		for i in 0..n {
			let mut d = Vec::new();
			let p = rig.parent[i];
			if p != NONE {
				d.push(if group[i] != NONE && group[i] == group[p as usize] { p } else { last(p) });
			}
			cons(i).iter().filter(|c| !c.mute).take_while(|c| !is_chain(c)).for_each(|c| reads(c, &mut d));
			needs.push(d);
		}
		for (g, l) in groups.iter().enumerate() {
			let mut d: Vec<u32> = (0..n as u32).filter(|b| group[*b as usize] == g as u32).collect();
			for c in l {
				let p = rig.parent[c.bones[0] as usize];
				if p != NONE {
					d.push(last(p));
				}
				d.push(c.owner);
				cons(c.owner as usize).iter().filter(|c| !c.mute).skip_while(|c| !is_chain(c)).for_each(|c| reads(c, &mut d));
			}
			d.retain(|x| *x != (n + g) as u32);
			needs.push(d);
		}
		let mut state = vec![0u8; needs.len()];
		let mut steps = Vec::new();
		let mut groups: Vec<Option<Vec<Chain>>> = groups.into_iter().map(Some).collect();
		for first in rig.order.iter().copied().chain(n as u32..needs.len() as u32) {
			let mut stack = vec![(first, 0usize)];
			while let Some((k, at)) = stack.pop() {
				if at == 0 {
					if state[k as usize] != 0 {
						continue;
					}
					state[k as usize] = 1;
				}
				if let Some(d) = needs[k as usize].get(at) {
					stack.push((k, at + 1));
					// a circle is cut where it closes
					if state[*d as usize] == 0 {
						stack.push((*d, 0));
					}
					continue;
				}
				state[k as usize] = 2;
				if (k as usize) < n {
					steps.push(Step::Bone(k));
				} else if let Some(l) = groups[k as usize - n].take().filter(|l| !l.is_empty()) {
					steps.push(Step::Chains(l));
				}
			}
		}
		Program { steps }
	}
}
type Kept = FxHashMap<(u32, u64, u32, u64), Arc<Program>>;
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);

/// Everything the solving of one armature reads.
struct Work<'a> {
	doc: &'a Document,
	world: &'a World,
	id: Id<Object>,
	/// the armature object in the world, and back
	at: Mat4,
	back: Mat4,
	rig: &'a Rig,
	ch: &'a [Option<&'a PoseBone>],
}
/// Where every bone is, in armature space.
pub fn bones(doc: &Document, world: &World, id: Id<Object>, o: &Object, rig: &Rig, key: (u32, u64)) -> Vec<Mat4> {
	let ch = channels(o, rig);
	let mut pose = rig.rest.clone();
	if !ch.iter().flatten().any(|c| !c.constraints.is_empty()) {
		for &i in &rig.order {
			pose[i as usize] = forward(rig, &pose, i as usize, ch[i as usize]);
		}
		return pose;
	}
	let k = (key.0, key.1, id.idx, structure(&ch));
	let kept = KEPT.lock().get(&k).cloned();
	let prog = kept.unwrap_or_else(|| {
		let p = Arc::new(Program::new(rig, id, &ch));
		let mut c = KEPT.lock();
		if c.len() > 256 {
			c.clear();
		}
		c.insert(k, p.clone());
		p
	});
	let at = world.matrix(id);
	let w = Work { doc, world, id, at, back: at.inverse(), rig, ch: &ch };
	for s in &prog.steps {
		match s {
			Step::Bone(i) => {
				let i = *i as usize;
				let c = ch[i];
				pose[i] = forward(rig, &pose, i, c);
				if let Some(c) = c.filter(|c| !c.constraints.is_empty()) {
					w.constrain(&mut pose, i, c.constraints.iter().take_while(|c| !is_chain(c)));
				}
			}
			Step::Chains(l) => {
				let many = l.len() > 1 && l.iter().all(|c| ch[c.owner as usize].unwrap().constraints[c.con].kind == "ik");
				if many {
					w.tree(&mut pose, l);
				}
				for c in l {
					// what is left after the shared bones have settled
					w.chain(&mut pose, c, if many { c.own } else { 0 });
				}
				for c in l {
					// constraints further down the stack act on the result
					let i = c.owner as usize;
					w.constrain(&mut pose, i, ch[i].unwrap().constraints[c.con + 1..].iter().take_while(|c| !is_chain(c)));
				}
			}
		}
	}
	pose
}
/// Called by the evaluator for every armature object.
pub fn solve(doc: &Document, world: &World, id: Id<Object>) -> Pose {
	let Some(o) = doc.objects.get(id) else { return Pose::default() };
	let Some(a) = o.data_id::<Armature>() else { return Pose::default() };
	let (Some(slot), Some(rig)) = (doc.armatures.slot(a), rig_of(doc, a)) else { return Pose::default() };
	let still = slot.item.rest_position;
	let pose = if still { rig.rest.clone() } else { bones(doc, world, id, o, &rig, (a.idx, slot.stamp)) };
	let mut skin: Vec<Mat4>;
	if rig.bendy.is_empty() {
		skin = pose.iter().zip(&rig.inv).map(|(p, i)| *p * *i).collect();
	} else {
		skin = vec![Mat4::IDENTITY; *rig.first.last().unwrap() as usize];
		for i in 0..rig.len() {
			skin[rig.first[i] as usize] = pose[i] * rig.inv[i];
		}
		for b in &rig.bendy {
			let ch = if still { None } else { o.pose.get(&rig.names[b.bone as usize]) };
			let to = rig.first[b.bone as usize] as usize + 1;
			for (k, (m, r)) in joints(&rig, b, &pose, ch).0.iter().zip(&b.rest_inv).enumerate() {
				skin[to + k] = *m * *r;
			}
		}
	}
	Pose { index: rig.index.clone(), bones: pose, skin, first: rig.first.clone() }
}

impl<'a> Work<'a> {
	fn ctx<'b>(&'b self, con: &'b Constraint, pose: &'b [Mat4], i: usize) -> Ctx<'b> {
		Ctx::new(self.doc, self.world, con, self.id, self.at, Some(Side { rig: self.rig, pose, bone: i }))
	}
	fn constrain<'c>(&self, pose: &mut [Mat4], i: usize, list: impl Iterator<Item = &'c Constraint>) {
		let mut m = None;
		for c in list.filter(|c| !c.mute && c.influence > 0.0) {
			let now = m.unwrap_or(self.at * pose[i]);
			m = Some(constraint::apply(&self.ctx(c, pose, i), now));
		}
		if let Some(m) = m {
			pose[i] = self.back * m;
		}
	}
	fn chain(&self, pose: &mut [Mat4], c: &Chain, from: usize) {
		let con = &self.ch[c.owner as usize].unwrap().constraints[c.con];
		if con.influence <= 0.0 || from >= c.bones.len() {
			return;
		}
		let done = if con.kind == "ik" { self.reach(pose, c, &c.bones[from..], con) } else { self.spline(pose, c, con) };
		let Some(new) = done.filter(|l| l.iter().all(|m| m.is_finite())) else { return };
		let old: Vec<Mat4> = c.bones[from..].iter().map(|b| pose[*b as usize]).collect();
		let mut moved: Vec<(u32, Mat4)> = Vec::new();
		for ((b, n), o) in c.bones[from..].iter().zip(&new).zip(&old) {
			pose[*b as usize] = *n;
			if !c.carry.is_empty() {
				moved.push((*b, *n * o.inverse()));
			}
		}
		for (b, p) in &c.carry {
			if let Some(d) = moved.iter().find(|m| m.0 == *p).map(|m| m.1) {
				pose[*b as usize] = d * pose[*b as usize];
				moved.push((*b, d));
			}
		}
	}
	/// Goal, joints with the end, and what the tip is turned by when it turns with the target.
	fn aim(&self, pose: &[Mat4], c: &Chain, bones: &[u32], con: &Constraint) -> Option<(Vec3, Vec<Vec3>, Option<Quat>)> {
		if con.target == Id::NONE {
			return None;
		}
		let n = bones.len();
		let x = self.ctx(con, pose, c.owner as usize);
		let target = self.back * x.place(con.target, &con.subtarget, x.f("head_tail"))?;
		let mut goal = target.w_axis.truncate();
		let mut points: Vec<Vec3> = bones.iter().map(|b| pose[*b as usize].w_axis.truncate()).collect();
		let tip = bones[n - 1] as usize;
		points.push(if x.b("use_tail") { tail(self.rig, pose, tip) } else { pose[c.owner as usize].w_axis.truncate() });
		// a tip that turns with the target is set, and the rest of the chain reaches for its head
		let fixed = (x.b("use_rotation") && c.bones.len() > 1).then(|| turn_of(target) * turn_of(pose[tip]).inverse());
		if let Some(q) = fixed {
			goal -= q * (points[n] - points[n - 1]);
		}
		Some((goal, points, fixed))
	}
	fn joint(&self, pose: &[Mat4], b: u32) -> (Quat, Joint) {
		let c = self.ch[b as usize];
		let base = turn_of(self.rig.base(pose, b as usize));
		let j = Joint {
			parent: usize::MAX,
			at: Vec3::ZERO,
			rest: base,
			now: base.inverse() * turn_of(pose[b as usize]),
			lock: c.map_or([false; 3], |c| [c.lock_ik_x, c.lock_ik_y, c.lock_ik_z]),
			limit: c.filter(|c| c.ik_limit).map(|c| (c.ik_min, c.ik_max)),
			stiffness: c.map_or(Vec3::ZERO, |c| c.ik_stiffness),
		};
		(base, j)
	}
	/// Chains with bones in common are solved together.
	fn tree(&self, pose: &mut [Mat4], l: &[Chain]) {
		let mut bones: Vec<u32> = l.iter().flat_map(|c| &c.bones).copied().collect();
		bones.sort_by_key(|b| (self.rig.depth[*b as usize], *b));
		bones.dedup();
		let spot = |b: u32| bones.iter().position(|x| *x == b);
		let rots: Vec<Quat> = bones.iter().map(|b| turn_of(pose[*b as usize])).collect();
		let heads: Vec<Vec3> = bones.iter().map(|b| pose[*b as usize].w_axis.truncate()).collect();
		let joints: Vec<Joint> = bones
			.iter()
			.enumerate()
			.map(|(i, b)| {
				let (base, mut j) = self.joint(pose, *b);
				let p = self.rig.parent[*b as usize];
				j.at = heads[i];
				if p != NONE
					&& let Some(p) = spot(p)
				{
					j.parent = p;
					j.at = rots[p].inverse() * (heads[i] - heads[p]);
					j.rest = rots[p].inverse() * base;
				}
				j
			})
			.collect();
		let mut rounds = 1;
		let ends: Vec<End> = l
			.iter()
			.filter_map(|c| {
				let con = &self.ch[c.owner as usize].unwrap().constraints[c.con];
				let (goal, points, fixed) = self.aim(pose, c, &c.bones, con)?;
				let n = c.bones.len() - fixed.is_some() as usize;
				let joint = spot(c.bones[n - 1])?;
				rounds = rounds.max(self.ctx(con, pose, c.owner as usize).i("iterations").clamp(1, 10000) as usize);
				Some(End { joint, arm: rots[joint].inverse() * (points[n] - points[n - 1]), goal: points[n].lerp(goal, con.influence.clamp(0.0, 1.0)) })
			})
			.collect();
		if ends.is_empty() {
			return;
		}
		let now = ik::limited(&joints, &ends, rounds);
		for ((b, (p, q)), r) in bones.iter().zip(ik::frames(&joints, |i| now[i])).zip(&rots) {
			let mut m = Mat4::from_quat((q * r.inverse()).normalize()) * pose[*b as usize];
			m.w_axis = p.extend(1.0);
			pose[*b as usize] = m;
		}
	}
	fn reach(&self, pose: &[Mat4], c: &Chain, bones: &[u32], con: &Constraint) -> Option<Vec<Mat4>> {
		let n = bones.len();
		let x = self.ctx(con, pose, c.owner as usize);
		let (goal, points, fixed) = self.aim(pose, c, bones, con)?;
		let m = n - fixed.is_some() as usize;
		if m == 0 {
			return Some(self.lay(pose, bones, &points, &[fixed?], &[1.0], con.influence));
		}
		let mut len: Vec<f32> = (0..m).map(|i| points[i].distance(points[i + 1])).collect();
		let total: f32 = len.iter().sum();
		if total <= 1e-9 {
			return None;
		}
		let grown: Vec<f32> = {
			let mut w: Vec<f32> = bones[..m].iter().map(|b| self.ch[*b as usize].map_or(0.0, |c| c.ik_stretch.max(0.0))).collect();
			if w.iter().all(|w| *w == 0.0) {
				w.fill(1.0);
			}
			let far = goal.distance(points[0]) - total;
			let give: f32 = w.iter().zip(&len).map(|(w, l)| w * l).sum();
			if x.b("use_stretch") && far > 0.0 && give > 0.0 { w.iter().map(|w| 1.0 + w * far / give).collect() } else { vec![1.0; m] }
		};
		len.iter_mut().zip(&grown).for_each(|(l, g)| *l *= g);
		let pole = (x.object("pole_target") != Id::NONE).then(|| x.place(x.object("pole_target"), x.s("pole_subtarget"), 0.0)).flatten().map(|p| Pole { at: (self.back * p).w_axis.truncate(), angle: x.f("pole_angle") });
		let bound = m > 1 && bones[..m].iter().any(|b| self.ch[*b as usize].is_some_and(|c| c.ik_limit || c.lock_ik_x || c.lock_ik_y || c.lock_ik_z || c.ik_stiffness != Vec3::ZERO));
		let hinge = pose[bones[0] as usize].x_axis.truncate().normalize_or(Vec3::X);
		let soft = x.f("softness");
		let rounds = x.i("iterations").clamp(1, 10000) as usize;
		let mut turns = if bound { self.bound(pose, &bones[..m], &points, &grown, goal, pole, soft, rounds) } else { ik::free(&points[..=m], &len, goal, pole, hinge, soft, rounds).turns };
		if let Some(q) = fixed {
			turns.push(q);
		}
		let grown: Vec<f32> = grown.into_iter().chain(fixed.map(|_| 1.0)).collect();
		Some(self.lay(pose, bones, &points, &turns, &grown, con.influence))
	}
	/// Joints that may not turn freely.
	#[allow(clippy::too_many_arguments)]
	fn bound(&self, pose: &[Mat4], bones: &[u32], points: &[Vec3], grown: &[f32], goal: Vec3, pole: Option<Pole>, soft: f32, rounds: usize) -> Vec<Quat> {
		let n = bones.len();
		let rots: Vec<Quat> = bones.iter().map(|b| turn_of(pose[*b as usize])).collect();
		let arm: Vec<Vec3> = (0..n).map(|i| rots[i].inverse() * (points[i + 1] - points[i]) * grown[i]).collect();
		let mut joints: Vec<Joint> = (0..n)
			.map(|i| {
				let (base, mut j) = self.joint(pose, bones[i]);
				j.at = points[0];
				if i > 0 {
					(j.parent, j.at, j.rest) = (i - 1, arm[i - 1], rots[i - 1].inverse() * base);
				}
				j
			})
			.collect();
		let total: f32 = arm.iter().map(|a| a.length()).sum();
		let way = goal - points[0];
		let goal = points[0] + way.normalize_or(Vec3::Y) * ik::soften(way.length(), total, soft);
		let root_free = joints[0].limit.is_none() && joints[0].lock == [false; 3];
		// a stretched chain has no way to bend that is better than another: give it one its joints allow
		let straight = (0..n - 1).all(|i| (points[i + 1] - points[i]).cross(points[i + 2] - points[i + 1]).length() < 1e-4 * total * total);
		if straight {
			for j in &mut joints[1..] {
				let a = [0, 2, 1].into_iter().find(|a| !j.lock[*a] && j.limit.is_none_or(|l| l.1[*a] - l.0[*a] > 1e-3));
				if let Some(a) = a {
					let v = match j.limit {
						Some((lo, hi)) if hi[a] < -lo[a] => -0.15,
						_ => 0.15,
					};
					j.now *= Quat::from_scaled_axis(Vec3::AXES[a] * v);
				}
			}
		}
		let last = End { joint: n - 1, arm: arm[n - 1], goal };
		// joints in space for turns from rest, the end included
		let spots = |joints: &[Joint], now: &[Quat]| {
			let f = ik::frames(joints, |i| now[i]);
			let mut p: Vec<Vec3> = f.iter().map(|f| f.0).collect();
			p.push(f[n - 1].0 + f[n - 1].1 * last.arm);
			p
		};
		if root_free {
			// start with the end in the right direction: fewer steps, no surprises
			let e = spots(&joints, &joints.iter().map(|j| j.now).collect::<Vec<_>>());
			let q = arc((e[n] - points[0]).normalize_or(Vec3::Y), way.normalize_or(Vec3::Y), Vec3::X);
			joints[0].now = joints[0].rest.inverse() * q * joints[0].rest * joints[0].now;
		}
		let mut now = ik::limited(&joints, &[last], rounds);
		if let (Some(p), true) = (pole, root_free) {
			let e = spots(&joints, &now);
			let dir = (e[n] - e[0]).normalize_or(Vec3::Y);
			let flat = |v: Vec3| v - dir * dir.dot(v);
			let side = flat(e[1..n].iter().map(|p| *p - e[0]).sum());
			let want = flat(p.at - e[0]);
			if side.length() > 1e-5 * total && want.length() > 1e-6 * total {
				let q = Quat::from_axis_angle(dir, dir.dot(side.cross(want)).atan2(side.dot(want)) + p.angle);
				now[0] = joints[0].rest.inverse() * q * joints[0].rest * now[0];
			}
		}
		ik::frames(&joints, |i| now[i]).iter().zip(&rots).map(|(f, r)| (f.1 * r.inverse()).normalize()).collect()
	}
	/// Turn every bone about its joint, `share` of the way.
	fn lay(&self, pose: &[Mat4], bones: &[u32], points: &[Vec3], turns: &[Quat], grown: &[f32], share: f32) -> Vec<Mat4> {
		let mut p = points[0];
		let mut before = (Quat::IDENTITY, Quat::IDENTITY);
		bones
			.iter()
			.enumerate()
			.map(|(i, b)| {
				let q = if share >= 1.0 { turns[i] } else { (before.1 * Quat::IDENTITY.slerp(before.0.inverse() * turns[i], share)).normalize() };
				before = (turns[i], q);
				let g = 1.0 + (grown[i] - 1.0) * share.min(1.0);
				let mut l = Mat3::from_quat(q) * Mat3::from_mat4(pose[*b as usize]);
				l.y_axis *= g;
				let mut m = Mat4::from_mat3(l);
				m.w_axis = p.extend(1.0);
				p += q * (points[i + 1] - points[i]) * g;
				m
			})
			.collect()
	}
	fn spline(&self, pose: &[Mat4], c: &Chain, con: &Constraint) -> Option<Vec<Mat4>> {
		let (rig, n) = (self.rig, c.bones.len());
		let x = self.ctx(con, pose, c.owner as usize);
		let (path, at) = x.curve()?;
		let path: Path = path.moved(self.back * at)?;
		let rest: Vec<f32> = c.bones.iter().map(|b| rig.length[*b as usize].max(1e-9)).collect();
		let own: Vec<Vec3> = c.bones.iter().map(|b| decompose(pose[*b as usize]).0).collect();
		let start = x.f("offset");
		let total: f32 = rest.iter().sum();
		let long = path.length() - start;
		let mut s = start;
		let mut p = vec![path.at_length(s)];
		for i in 0..n {
			if x.s("y_scale_mode") == "fit_curve" {
				s += long * if x.b("use_even_divisions") { 1.0 / n as f32 } else { rest[i] / total };
				p.push(path.at_length(if path.cyclic && i == n - 1 { s - 1e-5 * path.length() } else { s }));
			} else {
				// the next point of the curve that is one bone away
				let l = rest[i] * if x.s("y_scale_mode") == "bone_original" { own[i].y } else { 1.0 };
				let from = p[i].p;
				let step = l / 16.0;
				let mut hi = s + l;
				while path.at_length(hi).p.distance(from) < l && hi < s + 40.0 * l {
					hi += step;
				}
				let mut lo = s;
				for _ in 0..30 {
					let m = 0.5 * (lo + hi);
					if path.at_length(m).p.distance(from) < l { lo = m } else { hi = m }
				}
				s = hi;
				p.push(path.at_length(s));
			}
		}
		let shift = if x.b("use_chain_offset") { pose[c.bones[0] as usize].w_axis.truncate() - p[0].p } else { Vec3::ZERO };
		let mut q = Quat::IDENTITY;
		let mut out: Vec<Mat4> = Vec::with_capacity(n);
		for i in 0..n {
			let m = pose[c.bones[i] as usize];
			let r = Quat::from_mat3(&decompose(m).1);
			let way = p[i + 1].p - p[i].p;
			let y = way.normalize_or(q * r * Vec3::Y);
			q = (arc(q * r * Vec3::Y, y, q * r * Vec3::X) * q).normalize();
			let turn = Quat::from_axis_angle(y, 0.5 * (p[i].tilt + p[i + 1].tilt)) * q * r;
			let stretch = way.length() / rest[i];
			let mut side = match x.s("xz_scale_mode") {
				"bone_original" => Vec2::new(own[i].x, own[i].z),
				"inverse_preserve" => Vec2::splat(1.0 / stretch.max(1e-6)),
				"volume_preserve" => Vec2::splat(stretch.max(1e-6).powf(-0.5 * x.f("bulge"))),
				_ => Vec2::ONE,
			};
			if x.b("use_curve_radius") {
				side *= 0.5 * (p[i].radius + p[i + 1].radius);
			}
			let new = constraint::join(Vec3::new(side.x, stretch, side.y), Mat3::from_quat(turn), p[i].p + shift);
			out.push(if con.influence >= 1.0 { new } else { r3d_eval::blend(m, new, con.influence) });
		}
		Some(out)
	}
}
fn turn_of(m: Mat4) -> Quat {
	Quat::from_mat3(&decompose(m).1)
}
pub fn tail(rig: &Rig, pose: &[Mat4], i: usize) -> Vec3 {
	(pose[i].w_axis + pose[i].y_axis * rig.length[i]).truncate()
}

/// Matrices of a bendy bone at its joints, in armature space: a Bezier curve that leaves and arrives in the direction
/// of its neighbours, cut into pieces of equal length. Also the turn of the next bone about this one.
pub fn joints(rig: &Rig, b: &Bendy, pose: &[Mat4], ch: Option<&PoseBone>) -> (Vec<Mat4>, f32) {
	let i = b.bone as usize;
	let (m, len, n) = (pose[i], rig.length[i].max(1e-9), b.segments);
	let back = m.inverse();
	let seen = |k: u32| back.transform_vector3(pose[k as usize].y_axis.truncate()).normalize_or(Vec3::Y);
	let way = |k: u32, named: bool| {
		if k == NONE {
			return Vec3::Y;
		}
		let d = seen(k);
		if named { d } else { (d + Vec3::Y).normalize_or(Vec3::Y) }
	};
	let (t0, t1) = (way(b.prev, b.named[0]), way(b.next, b.named[1]));
	let z = PoseBone::default();
	let c = ch.unwrap_or(&z);
	// handles of this length make a quarter circle out of a right angle
	let k = 0.3905 * len;
	let p0 = Vec3::ZERO;
	let p3 = Vec3::Y * len;
	let p1 = p0 + t0 * k * c.bbone_ease_in + Vec3::new(c.bbone_curve_in.x, 0.0, c.bbone_curve_in.y);
	let p2 = p3 - t1 * k * c.bbone_ease_out + Vec3::new(c.bbone_curve_out.x, 0.0, c.bbone_curve_out.y);
	const FINE: usize = 48;
	let bez = |u: f32| {
		let v = 1.0 - u;
		p0 * (v * v * v) + p1 * (3.0 * v * v * u) + p2 * (3.0 * v * u * u) + p3 * (u * u * u)
	};
	let slope = |u: f32| {
		let v = 1.0 - u;
		((p1 - p0) * (v * v) + (p2 - p1) * (2.0 * v * u) + (p3 - p2) * (u * u)).normalize_or(Vec3::Y)
	};
	let mut run = [0f32; FINE + 1];
	let mut last = p0;
	for j in 1..=FINE {
		let q = bez(j as f32 / FINE as f32);
		run[j] = run[j - 1] + q.distance(last);
		last = q;
	}
	let total = run[FINE];
	let mut at = Vec::with_capacity(n + 1);
	let mut j = 0;
	for s in 0..=n {
		let want = total * s as f32 / n as f32;
		while j + 1 < FINE && run[j + 1] < want {
			j += 1;
		}
		let u = (j as f32 + ((want - run[j]) / (run[j + 1] - run[j]).max(1e-12)).clamp(0.0, 1.0)) / FINE as f32;
		at.push((bez(u), slope(u)));
	}
	// carry the side along the curve without spin, then add the turns asked for and those of the next bone
	let mut q = arc(Vec3::Y, at[0].1, Vec3::X);
	let mut turn = Vec::with_capacity(n + 1);
	let mut d = at[0].1;
	for a in &at {
		q = arc(d, a.1, q * Vec3::X) * q;
		d = a.1;
		turn.push(q);
	}
	let twist = |q: Quat| 2.0 * q.y.atan2(q.w);
	let end = {
		// how far the carried side is off the plain turn towards the last direction
		let off = twist(arc(Vec3::Y, d, Vec3::X).inverse() * q);
		let next = if b.next == NONE {
			0.0
		} else {
			let r = Quat::from_mat3(&decompose(back * pose[b.next as usize]).1);
			let y = r * Vec3::Y;
			twist(arc(Vec3::Y, y, Vec3::X).inverse() * r)
		};
		b.twist + wrap(next - off - b.twist)
	};
	let stretch = total / len;
	let out = at
		.iter()
		.zip(turn)
		.enumerate()
		.map(|(k, (a, q))| {
			let u = k as f32 / n as f32;
			let roll = c.bbone_roll_in + (c.bbone_roll_out - c.bbone_roll_in + end) * u;
			let s = c.bbone_scale_in + (c.bbone_scale_out - c.bbone_scale_in) * u;
			m * constraint::join(Vec3::new(s, stretch, s), Mat3::from_quat(q * Quat::from_rotation_y(roll)), a.0)
		})
		.collect();
	(out, end)
}
fn wrap(a: f32) -> f32 {
	a - (a / std::f32::consts::TAU).round() * std::f32::consts::TAU
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::*;
	use r3d_core::RotationMode;
	use std::f32::consts::{FRAC_PI_2, PI};
	fn at(w: &World, o: Id<Object>, b: &str) -> Vec3 {
		w.matrix(o).transform_point3(w.poses[&o].get(b).unwrap().w_axis.truncate())
	}
	fn end(d: &Document, w: &World, o: Id<Object>, b: &str) -> Vec3 {
		let rig = rig_of(d, d.objects.get(o).unwrap().data_id().unwrap()).unwrap();
		w.matrix(o).transform_point3(tail(&rig, &w.poses[&o].bones, rig.bone(b).unwrap()))
	}
	fn near(a: Vec3, b: Vec3, t: f32) {
		assert!(a.distance(b) < t, "{a} is not {b}");
	}
	const Z: Vec3 = Vec3::Z;
	fn leg() -> (Document, Id<Object>) {
		arm(&[("thigh", "", Z * 2.0, Vec3::new(0.0, -0.1, 1.0)), ("shin", "thigh", Vec3::new(0.0, -0.1, 1.0), Vec3::ZERO), ("foot", "shin", Vec3::ZERO, Vec3::new(0.0, -0.4, 0.0))])
	}
	#[test]
	fn children_follow_and_inherit_what_they_are_told_to() {
		let (mut d, o) = arm(&[("a", "", Vec3::ZERO, Z), ("b", "a", Z, Z * 2.0), ("c", "b", Z * 2.0, Z * 3.0)]);
		pose(&mut d, o, "a").rotation_quaternion = Quat::from_rotation_x(FRAC_PI_2);
		pose(&mut d, o, "a").scale = Vec3::new(1.0, 2.0, 1.0);
		let w = World::new(&d);
		// the bone's X is the world's X here, and it falls towards -Y
		near(at(&w, o, "b"), Vec3::new(0.0, -2.0, 0.0), 1e-5);
		near(at(&w, o, "c"), Vec3::new(0.0, -4.0, 0.0), 1e-5);
		let a = d.objects.get(o).unwrap().data_id::<Armature>().unwrap();
		let set = |d: &mut Document, r: bool, s: &str| {
			let b = &mut d.armatures.get_mut(a).unwrap().bones[1];
			(b.inherit_rotation, b.inherit_scale) = (r, s.into());
		};
		set(&mut d, false, "none");
		let w = World::new(&d);
		near(at(&w, o, "b"), Vec3::new(0.0, -2.0, 0.0), 1e-5);
		near(at(&w, o, "c"), Vec3::new(0.0, -2.0, 1.0), 1e-5);
		set(&mut d, true, "average");
		near(at(&World::new(&d), o, "c"), Vec3::new(0.0, -2.0 - 2f32.cbrt(), 0.0), 1e-5);
		// the inverse gives the channels back, whatever is inherited
		for (r, s) in [(true, "full"), (false, "full"), (true, "none"), (false, "aligned"), (true, "fix_shear"), (true, "average")] {
			set(&mut d, r, s);
			for local in [true, false] {
				d.armatures.get_mut(a).unwrap().bones[1].local_location = local;
				let rig = Rig::new(d.armatures.get(a).unwrap());
				let w = World::new(&d);
				let l = Mat4::from_translation(Vec3::new(0.1, 0.2, 0.3)) * Mat4::from_rotation_y(0.4);
				let p = &w.poses[&o].bones;
				let c = PoseBone { location: Vec3::new(0.1, 0.2, 0.3), rotation_quaternion: Quat::from_rotation_y(0.4), ..Default::default() };
				assert!(inverse(&rig, p, 1, forward(&rig, p, 1, Some(&c))).abs_diff_eq(l, 1e-5), "{r} {s}");
			}
		}
	}
	#[test]
	fn two_bone_leg_reaches_and_the_foot_follows() {
		let (mut d, o) = leg();
		d.objects.get_mut(o).unwrap().location = Vec3::new(3.0, 0.0, 0.0);
		d.objects.get_mut(o).unwrap().rotation_euler = Vec3::new(0.0, 0.0, 1.0);
		let goal = Vec3::new(3.2, 0.3, 0.6);
		let t = empty(&mut d, "goal", goal);
		let k = empty(&mut d, "knee", Vec3::new(3.0, -5.0, 1.0));
		pose(&mut d, o, "shin").constraints.push(con("ik", t, "", &[("chain_count", 2i64.into()), ("pole_target", Value::Ref(k.into()))]));
		let w = World::new(&d);
		near(end(&d, &w, o, "shin"), goal, 1e-4);
		near(at(&w, o, "foot"), goal, 1e-4);
		near(at(&w, o, "thigh"), Vec3::new(3.0, 0.0, 2.0), 1e-5);
		// the knee is in the plane through hip, goal and pole
		let (h, q) = (Vec3::new(3.0, 0.0, 2.0), at(&w, o, "shin"));
		let n = (goal - h).cross(Vec3::new(3.0, -5.0, 1.0) - h).normalize();
		assert!((q - h).dot(n).abs() < 1e-4 && q.y < 0.0);
		// half the influence is between the two, and out of reach the leg points at the goal
		d.objects.get_mut(o).unwrap().pose.get_mut("shin").unwrap().constraints[0].influence = 0.0;
		near(at(&World::new(&d), o, "foot"), Vec3::new(3.0, 0.0, 0.0), 1e-5);
		d.objects.get_mut(o).unwrap().pose.get_mut("shin").unwrap().constraints[0].influence = 1.0;
		d.objects.get_mut(t).unwrap().location = Vec3::new(3.0, 0.0, -5.0);
		near(at(&World::new(&d), o, "foot"), Vec3::new(3.0, 0.0, 2.0 - 2.0 * 1.01f32.sqrt()), 1e-4);
		// stretch gets there
		d.objects.get_mut(o).unwrap().pose.get_mut("shin").unwrap().constraints[0].params.insert("use_stretch".into(), true.into());
		near(at(&World::new(&d), o, "foot"), Vec3::new(3.0, 0.0, -5.0), 1e-4);
	}
	#[test]
	fn hinges_stay_inside_their_limits_and_the_foot_keeps_its_turn() {
		let (mut d, o) = leg();
		let t = empty(&mut d, "goal", Vec3::new(0.1, 0.4, 0.7));
		d.objects.get_mut(t).unwrap().rotation_euler = Vec3::new(0.3, 0.2, 0.9);
		let p = pose(&mut d, o, "shin");
		(p.lock_ik_y, p.lock_ik_z, p.ik_limit) = (true, true, true);
		p.ik_min = Vec3::new(-2.8, 0.0, 0.0);
		p.ik_max = Vec3::new(2.8, 0.0, 0.0);
		pose(&mut d, o, "foot").constraints.push(con("ik", t, "", &[("use_rotation", true.into()), ("iterations", 300i64.into())]));
		let w = World::new(&d);
		near(end(&d, &w, o, "foot"), Vec3::new(0.1, 0.4, 0.7), 1e-3);
		let r = decompose(*w.poses[&o].get("foot").unwrap()).1;
		assert!(r.abs_diff_eq(d.objects.get(t).unwrap().rotation(), 1e-4));
		let rig = rig_of(&d, d.objects.get(o).unwrap().data_id().unwrap()).unwrap();
		let l = inverse(&rig, &w.poses[&o].bones, 1, w.poses[&o].bones[1]);
		let e = r3d_core::mat_euler(decompose(l).1, RotationMode::Xyz);
		assert!(e.y.abs() < 1e-3 && e.z.abs() < 1e-3 && e.x.abs() > 0.3, "{e}");
	}
	#[test]
	fn long_chain_and_two_arms_on_one_spine() {
		let mut l: Vec<(String, String, Vec3, Vec3)> = (0..10).map(|i| (format!("t{i}"), if i > 0 { format!("t{}", i - 1) } else { String::new() }, Z * i as f32 * 0.2, Z * (i + 1) as f32 * 0.2)).collect();
		l.push(("l".into(), "t9".into(), Z * 2.0, Vec3::new(1.0, 0.0, 2.0)));
		l.push(("r".into(), "t9".into(), Z * 2.0, Vec3::new(-1.0, 0.0, 2.0)));
		let l: Vec<_> = l.iter().map(|b| (b.0.as_str(), b.1.as_str(), b.2, b.3)).collect();
		let (mut d, o) = arm(&l);
		let a = empty(&mut d, "a", Vec3::new(0.7, 0.3, 1.2));
		pose(&mut d, o, "t9").constraints.push(con("ik", a, "", &[]));
		let w = World::new(&d);
		near(end(&d, &w, o, "t9"), Vec3::new(0.7, 0.3, 1.2), 1e-3);
		// the bones that hang on it go along
		near(at(&w, o, "l"), Vec3::new(0.7, 0.3, 1.2), 1e-3);
		d.objects.get_mut(o).unwrap().pose.clear();
		let (x, y) = (Vec3::new(1.2, 0.4, 1.6), Vec3::new(-0.7, 0.5, 1.4));
		let (a, b) = (empty(&mut d, "x", x), empty(&mut d, "y", y));
		pose(&mut d, o, "l").constraints.push(con("ik", a, "", &[]));
		pose(&mut d, o, "r").constraints.push(con("ik", b, "", &[]));
		let w = World::new(&d);
		near(end(&d, &w, o, "r"), y, 0.02);
		near(end(&d, &w, o, "l"), x, 0.02);
	}
	#[test]
	fn order_comes_from_what_a_bone_reads() {
		// "a" copies "z", which is lower in the list and copies an IK tip
		let (mut d, o) = arm(&[("a", "", Vec3::ZERO, Z), ("u", "", Vec3::X, Vec3::new(1.0, -0.1, 1.0)), ("v", "u", Vec3::new(1.0, -0.1, 1.0), Vec3::new(1.0, 0.0, 2.0)), ("w", "v", Vec3::new(1.0, 0.0, 2.0), Vec3::new(1.0, 0.0, 3.0)), ("z", "", Vec3::ZERO, Z)]);
		let t = empty(&mut d, "t", Vec3::new(1.0, 1.0, 1.0));
		pose(&mut d, o, "a").constraints.push(con("copy_location", o, "z", &[]));
		pose(&mut d, o, "z").constraints.push(con("copy_location", o, "w", &[]));
		pose(&mut d, o, "v").constraints.push(con("ik", t, "", &[("chain_count", 2i64.into())]));
		let w = World::new(&d);
		near(at(&w, o, "a"), Vec3::ONE, 1e-4);
		// a circle does not hang
		pose(&mut d, o, "v").constraints[0].target = o;
		pose(&mut d, o, "v").constraints[0].subtarget = "a".into();
		assert!(World::new(&d).poses[&o].bones.iter().all(|m| m.is_finite()));
	}
	#[test]
	fn spline_ik_lays_bones_on_the_curve() {
		let l: Vec<(String, String, Vec3, Vec3)> = (0..8).map(|i| (format!("s{i}"), if i > 0 { format!("s{}", i - 1) } else { String::new() }, Z * i as f32 * 0.5, Z * (i + 1) as f32 * 0.5)).collect();
		let l: Vec<_> = l.iter().map(|b| (b.0.as_str(), b.1.as_str(), b.2, b.3)).collect();
		let (mut d, o) = arm(&l);
		let points = (0..=32).map(|i| { let a = PI * i as f32 / 32.0; r3d_core::CurvePoint { co: Vec3::new(2.0 * a.cos(), 2.0 * a.sin(), 0.0), ..Default::default() } }).collect();
		let c = d.curves.add(r3d_core::Curve { splines: vec![r3d_core::Spline { kind: r3d_core::SplineKind::CatmullRom, points, ..Default::default() }], ..Default::default() });
		let c = d.spawn(Object { location: Vec3::new(0.0, 0.0, 1.0), ..Object::new("c", Some(c.into())) }, None);
		pose(&mut d, o, "s7").constraints.push(con("spline_ik", c, "", &[("chain_count", 8i64.into())]));
		let w = World::new(&d);
		for i in 0..8 {
			let a = PI * i as f32 / 8.0;
			near(at(&w, o, &format!("s{i}")), Vec3::new(2.0 * a.cos(), 2.0 * a.sin(), 1.0), 0.01);
		}
		near(end(&d, &w, o, "s7"), Vec3::new(-2.0, 0.0, 1.0), 0.01);
		pose(&mut d, o, "s7").constraints[0].params.insert("y_scale_mode".into(), "none".into());
		let w = World::new(&d);
		for i in 1..8 {
			let (a, b) = (at(&w, o, &format!("s{}", i - 1)), at(&w, o, &format!("s{i}")));
			assert!((a.distance(b) - 0.5).abs() < 1e-3 && ((b - Z).length() - 2.0).abs() < 0.01);
		}
	}
	#[test]
	fn bendy_bones_make_arcs_and_rest_changes_nothing() {
		let (mut d, o) = arm(&[("a", "", Vec3::ZERO, Z), ("b", "a", Z, Vec3::new(0.3, 0.0, 2.0)), ("c", "b", Vec3::new(0.3, 0.0, 2.0), Vec3::new(0.3, 1.0, 2.0))]);
		let a = d.objects.get(o).unwrap().data_id::<Armature>().unwrap();
		for b in &mut d.armatures.get_mut(a).unwrap().bones {
			b.segments = 8;
		}
		let w = World::new(&d);
		assert_eq!(w.poses[&o].skin.len(), 30);
		assert!(w.poses[&o].skin.iter().all(|m| m.abs_diff_eq(Mat4::IDENTITY, 1e-5)));
		pose(&mut d, o, "b").rotation_quaternion = Quat::from_rotation_x(1.0);
		pose(&mut d, o, "c").rotation_quaternion = Quat::from_rotation_y(1.2);
		let w = World::new(&d);
		let p = &w.poses[&o];
		let rig = rig_of(&d, a).unwrap();
		// joints start and end where the bones do, and neighbours meet
		let j: Vec<Vec<Mat4>> = rig.bendy.iter().map(|b| joints(&rig, b, &p.bones, None).0).collect();
		for i in 0..3 {
			near(j[i][0].w_axis.truncate(), p.bones[i].w_axis.truncate(), 1e-5);
			near(j[i][8].w_axis.truncate(), tail(&rig, &p.bones, i), 1e-5);
		}
		for i in 0..2 {
			assert!(j[i][8].y_axis.truncate().normalize().dot(j[i + 1][0].y_axis.truncate().normalize()) > 0.9999, "no corner between bones");
		}
	}
	#[test]
	#[ignore]
	fn bench_pose() {
		let n = 1000;
		let l: Vec<(String, String, Vec3, Vec3)> = (0..n).map(|i| (format!("b{i:04}"), if i % 50 > 0 { format!("b{:04}", i - 1) } else { String::new() }, Vec3::new((i / 50) as f32, 0.0, (i % 50) as f32), Vec3::new((i / 50) as f32, 0.0, (i % 50 + 1) as f32))).collect();
		let l: Vec<_> = l.iter().map(|b| (b.0.as_str(), b.1.as_str(), b.2, b.3)).collect();
		let (mut d, o) = arm(&l);
		for i in 0..n {
			pose(&mut d, o, &format!("b{i:04}")).rotation_quaternion = Quat::from_rotation_x(0.01 * i as f32);
		}
		let time = |d: &Document, what: &str| {
			World::new(d);
			let t = std::time::Instant::now();
			for _ in 0..200 {
				std::hint::black_box(World::new(d));
			}
			eprintln!("{what}: {:.3} ms", t.elapsed().as_secs_f64() * 1000.0 / 200.0);
		};
		time(&d, "1000 bones, forward");
		let t = empty(&mut d, "t", Vec3::new(3.0, 5.0, 8.0));
		for c in 0..20 {
			for k in 0..5 {
				pose(&mut d, o, &format!("b{:04}", c * 50 + k * 10 + 5)).constraints.push(con("ik", t, "", &[("chain_count", 2i64.into())]));
				pose(&mut d, o, &format!("b{:04}", c * 50 + k * 10 + 7)).constraints.push(con("copy_rotation", o, "b0002", &[]));
			}
		}
		time(&d, "1000 bones, 100 two-bone chains and 100 copy rotations");
	}
}
