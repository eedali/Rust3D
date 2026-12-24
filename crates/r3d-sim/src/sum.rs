//! What a simulation was made from, as one number. Everything that can change the result goes in, over all time: settings,
//! arrays (by address, they are shared until somebody writes), transforms, animation, and the same of every object that
//! is read on the way. What cannot stays out: selection, visibility, names, the playhead.
use crate::engine::{self, Base, Job, on, physics_mod};
use glam::{Mat4, Vec3};
use r3d_core::defs::{self, DefKind};
use r3d_core::{Action, AnimData, Collection, Curve, DataRef, Document, Id, Mesh, Modifier, NlaStrip, NodeGroup, Object, Value};
use rustc_hash::FxHashSet;

pub struct Sum {
	a: u64,
	b: u64,
}
impl Default for Sum {
	fn default() -> Self {
		Sum { a: 0x9e37_79b9_7f4a_7c15, b: 0xc2b2_ae3d_27d4_eb4f }
	}
}
impl Sum {
	pub fn u(&mut self, x: u64) {
		self.a = (self.a ^ x).wrapping_mul(0xff51_afd7_ed55_8ccd).rotate_left(29);
		self.b = (self.b.wrapping_add(x)).wrapping_mul(0xc4ce_b9fe_1a85_ec53).rotate_left(31) ^ self.a;
	}
	pub fn f(&mut self, x: f32) {
		self.u(x.to_bits() as u64);
	}
	pub fn v(&mut self, x: Vec3) {
		self.f(x.x);
		self.f(x.y);
		self.f(x.z);
	}
	pub fn m(&mut self, x: Mat4) {
		x.to_cols_array().iter().for_each(|x| self.f(*x));
	}
	pub fn s(&mut self, x: &str) {
		self.u(x.len() as u64);
		x.as_bytes().chunks(8).for_each(|c| self.u(c.iter().fold(0, |a, b| a << 8 | *b as u64)));
	}
	pub fn done(&self) -> u64 {
		let mut x = self.a ^ self.b.rotate_left(17);
		x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		x ^ (x >> 31)
	}
}

/// Collects objects as it goes; each is looked at once.
struct Walk<'a> {
	doc: &'a Document,
	sum: Sum,
	render: bool,
	seen: FxHashSet<DataRef>,
	todo: Vec<Id<Object>>,
	/// something that rigid bodies move was met
	moved: bool,
}
impl Walk<'_> {
	fn push(&mut self, o: Id<Object>) {
		if o != Id::NONE && self.doc.objects.get(o).is_some() && self.seen.insert(o.into()) {
			self.todo.push(o);
		}
	}
	fn value(&mut self, v: &Value) {
		match v {
			Value::None => self.sum.u(1),
			Value::Bool(b) => self.sum.u(2 + *b as u64),
			Value::Int(b) => self.sum.u(*b as u64),
			Value::Float(b) => self.sum.u(b.to_bits()),
			Value::Vec2(b) => b.to_array().iter().for_each(|x| self.sum.f(*x)),
			Value::Vec3(b) => self.sum.v(*b),
			Value::Vec4(b) => b.to_array().iter().for_each(|x| self.sum.f(*x)),
			Value::Str(b) => self.sum.s(b),
			Value::Ref(r) => self.reference(*r),
			Value::List(l) => {
				self.sum.u(l.len() as u64);
				l.iter().for_each(|v| self.value(v));
			}
			Value::Map(m) => {
				for (k, v) in m {
					self.sum.s(k);
					self.value(v);
				}
			}
		}
	}
	fn reference(&mut self, r: DataRef) {
		self.sum.u((r.kind as u64) << 32 | r.idx as u64);
		if let Some(o) = r.id::<Object>() {
			self.push(o);
		} else if let Some(c) = r.id::<Collection>() {
			for c in self.doc.collection_tree(c) {
				for o in self.doc.collections.get(c).map(|c| c.objects.clone()).unwrap_or_default() {
					self.sum.u(o.idx as u64);
					self.push(o);
				}
			}
		} else if let Some(g) = r.id::<NodeGroup>() {
			self.group(g);
		} else if self.seen.insert(r) {
			self.data(r);
		}
	}
	fn group(&mut self, g: Id<NodeGroup>) {
		if !self.seen.insert(g.into()) {
			return;
		}
		let Some(x) = self.doc.node_groups.get(g) else { return };
		for n in &x.nodes.nodes {
			n.inputs.values().chain(n.params.values()).for_each(|v| {
				if let Value::Ref(r) = v {
					self.reference(*r);
				}
			});
			if n.group != Id::NONE {
				self.group(n.group);
			}
		}
		self.anim(&x.anim);
	}
	fn data(&mut self, r: DataRef) {
		let doc = self.doc;
		if let Some(m) = r.id::<Mesh>().and_then(|m| doc.meshes.get(m)) {
			for k in [m.positions.key(), m.corner_verts.key(), m.edges.key(), m.positions.len(), m.corner_verts.len()] {
				self.sum.u(k as u64);
			}
			for (n, a) in m.attrs.iter().filter(|a| !a.0.starts_with(".select") && !a.0.starts_with(".hide")) {
				self.sum.s(n);
				self.sum.u(a.data.key() as u64);
			}
			for k in &m.shape_keys {
				self.sum.u(k.positions.key() as u64);
				self.sum.f(if k.mute { 0.0 } else { k.value });
				self.sum.f(k.frame);
				self.sum.s(&k.relative_to);
				self.sum.s(&k.vertex_group);
			}
			self.sum.u(m.shape_absolute as u64);
			self.sum.f(m.shape_time);
		} else {
			self.sum.u(doc.stamp_of(r));
			if let Some(c) = r.id::<Curve>().and_then(|c| doc.curves.get(c)) {
				self.push(c.bevel_object);
				self.push(c.taper_object);
			}
		}
		if let Some(a) = doc.anim(r) {
			self.anim(a);
		}
	}
	fn anim(&mut self, a: &AnimData) {
		if a.is_empty() {
			return;
		}
		self.sum.s(&format!("{a:?}"));
		let mut l = vec![a.action];
		fn strips(s: &[NlaStrip], l: &mut Vec<Id<Action>>) {
			for s in s {
				l.push(s.action);
				strips(&s.strips, l);
			}
		}
		a.nla.iter().for_each(|t| strips(&t.strips, &mut l));
		for i in l {
			self.sum.u(self.doc.actions.slot(i).map_or(0, |s| s.stamp));
		}
		for p in a.drivers.iter().flat_map(|d| &d.vars).flat_map(|v| [&v.path, &v.other]).filter(|p| !p.is_empty()) {
			if let Ok((r, _)) = self.doc.resolve(p) {
				match r.id::<Object>() {
					Some(o) => self.push(o),
					None => self.sum.u(self.doc.stamp_of(r)),
				}
			}
		}
	}
	/// One modifier: its settings, and what it reads.
	fn modifier(&mut self, id: Id<Object>, m: &Modifier, own: bool) {
		self.sum.s(&m.kind);
		// what a baked state was made from does not matter any more
		let baked = m.params.get("bake").and_then(|b| b.as_str()).filter(|b| !b.is_empty());
		if let Some(b) = baked {
			return self.sum.s(b);
		}
		let kind = physics_mod(m);
		let looks = kind.as_ref().filter(|_| own).map_or(&[][..], |k| k.looks);
		for (k, v) in m.params.iter().filter(|x| !looks.contains(&x.0.as_str())) {
			self.sum.s(k);
			self.value(v);
		}
		if let Some((s, _)) = r3d_eval::watch(self.doc, m) {
			self.sum.u(s);
		}
		if let Some(k) = kind {
			for o in (k.reads)(self.doc, id, m) {
				self.sum.u(o.idx as u64);
				self.push(o);
			}
		}
	}
	fn object(&mut self, id: Id<Object>, upto: Option<usize>) {
		let doc = self.doc;
		let Some(o) = doc.objects.get(id) else { return };
		self.sum.u(id.idx as u64);
		self.sum.m(o.basis());
		if o.parent != Id::NONE {
			self.sum.u(o.parent.idx as u64);
			self.sum.s(&o.parent_bone);
			self.sum.m(o.parent_inverse);
			self.push(o.parent);
		}
		if let Some(d) = o.data {
			self.sum.u((d.kind as u64) << 32 | d.idx as u64);
			if self.seen.insert(d) {
				self.data(d);
			}
		}
		for (i, m) in o.modifiers.iter().enumerate().filter(|(i, _)| upto.is_none_or(|n| *i <= n)) {
			if Some(i) == upto || on(m, self.render) {
				self.modifier(id, m, Some(i) == upto);
			}
		}
		for m in o.physics.iter().filter(|m| m.show_viewport) {
			self.sum.s(&m.kind);
			for (k, v) in &m.params {
				self.sum.s(k);
				self.value(v);
			}
			self.moved |= m.kind == "rigid_body";
		}
		for c in o.constraints.iter().filter(|c| !c.mute) {
			self.sum.s(&format!("{c:?}"));
			r3d_eval::targets(c).collect::<Vec<_>>().into_iter().for_each(|t| self.push(t));
		}
		for (n, b) in &o.pose {
			self.sum.s(n);
			let b = r3d_core::PoseBone { selected: false, ..b.clone() };
			self.sum.s(&format!("{b:?}"));
			b.constraints.iter().flat_map(|c| r3d_eval::targets(c).collect::<Vec<_>>()).for_each(|t| self.push(t));
		}
		self.anim(&o.anim);
	}
}

/// Viewport and render can differ in what comes before a simulation. When they do not, they share the result.
pub fn same_for_render(doc: &Document) -> bool {
	doc.objects.iter().all(|(_, o)| {
		o.modifiers.iter().all(|m| {
			m.show_viewport == m.show_render && m.kind != "nodes" && defs::def(DefKind::Modifier, &m.kind).is_none_or(|d| !d.props.iter().any(|p| p.name.contains("render")) || d.category == r3d_eval::PHYSICS)
		})
	})
}

pub fn of(base: &Base, job: Job, render: bool) -> u64 {
	let doc = &base.still;
	let mut w = Walk { doc, sum: Sum::default(), render, seen: FxHashSet::default(), todo: Vec::new(), moved: false };
	let s = doc.active_scene();
	w.sum.v(s.gravity);
	w.sum.u(s.fps.to_bits());
	w.sum.u(render as u64);
	for (k, v) in s.simulation.iter().filter(|k| !["memory", "folder", "bake"].contains(&k.0.as_str())) {
		w.sum.s(k);
		w.value(v);
	}
	w.sum.u(engine::world_i(doc, "frame_start") as u64);
	w.anim(&s.anim);
	match job {
		Job::World => {
			let bake = s.simulation.get("bake").and_then(|b| b.as_str()).unwrap_or_default();
			if !bake.is_empty() {
				let mut h = Sum::default();
				h.s(bake);
				return h.done();
			}
			for o in crate::rigid::reads(doc) {
				w.push(o);
			}
		}
		Job::Modifier { object, index } => {
			w.seen.insert(object.into());
			if let Some(m) = doc.objects.get(object).and_then(|o| o.modifiers.get(index as usize)) {
				let b = m.params.get("bake").and_then(|b| b.as_str()).unwrap_or_default();
				if !b.is_empty() {
					let mut h = Sum::default();
					h.s(b);
					h.u(object.idx as u64);
					return h.done();
				}
			}
			w.object(object, Some(index as usize));
		}
	}
	while let Some(o) = w.todo.pop() {
		w.object(o, None);
	}
	if w.moved && job != Job::World && base.world {
		let k = base.sum(Job::World, false);
		w.sum.u(k);
	}
	w.sum.done()
}
