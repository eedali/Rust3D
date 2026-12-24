//! What a graph depends on, as one number, so that caches notice an edit and ignore a node that was only moved.
use r3d_core::{Collection, DataRef, Document, Id, Image, ImageSource, Node, NodeGroup, Value};
use rustc_hash::{FxHashSet, FxHasher};
use std::hash::{Hash, Hasher};

pub struct Watch<'a> {
	pub doc: &'a Document,
	pub sum: FxHasher,
	/// the frame matters
	pub time: bool,
	/// leave out numbers that are animated: they change by themselves
	pub still: bool,
	seen: FxHashSet<DataRef>,
}
impl<'a> Watch<'a> {
	pub fn new(doc: &'a Document, still: bool) -> Self {
		Watch { doc, sum: FxHasher::default(), time: false, still, seen: FxHashSet::default() }
	}
	pub fn value(&mut self, v: &Value) {
		match v {
			Value::None => 0u8.hash(&mut self.sum),
			Value::Bool(b) => b.hash(&mut self.sum),
			Value::Int(b) => b.hash(&mut self.sum),
			Value::Float(b) => b.to_bits().hash(&mut self.sum),
			Value::Vec2(b) => b.to_array().map(f32::to_bits).hash(&mut self.sum),
			Value::Vec3(b) => b.to_array().map(f32::to_bits).hash(&mut self.sum),
			Value::Vec4(b) => b.to_array().map(f32::to_bits).hash(&mut self.sum),
			Value::Str(b) => b.hash(&mut self.sum),
			Value::Ref(r) => self.reference(*r),
			Value::List(l) => {
				l.len().hash(&mut self.sum);
				l.iter().for_each(|v| self.value(v));
			}
			Value::Map(m) => {
				for (k, v) in m {
					k.hash(&mut self.sum);
					self.value(v);
				}
			}
		}
	}
	/// Objects are not looked into: whoever asks for their geometry is told when it changes.
	fn reference(&mut self, r: DataRef) {
		r.hash(&mut self.sum);
		if let Some(g) = r.id::<NodeGroup>() {
			self.group(g);
		} else if let Some(i) = r.id::<Image>() {
			self.doc.stamp_of(r).hash(&mut self.sum);
			self.time |= self.doc.images.get(i).is_some_and(|i| matches!(i.source, ImageSource::Sequence | ImageSource::Movie));
		} else if let Some(c) = r.id::<Collection>() {
			for c in self.doc.collection_tree(c) {
				for o in self.doc.collections.get(c).iter().flat_map(|c| &c.objects) {
					if let Some(x) = self.doc.objects.get(*o) {
						(o, x.hide_viewport, x.hide_render).hash(&mut self.sum);
					}
				}
			}
		}
	}
	pub fn group(&mut self, id: Id<NodeGroup>) {
		if !self.seen.insert(id.into()) {
			return;
		}
		let Some(g) = self.doc.node_groups.get(id) else { return };
		let values = !self.still || g.anim.is_empty();
		for n in g.nodes.nodes.iter().filter(|n| n.kind != "frame") {
			self.node(n, values);
		}
		g.nodes.links.hash(&mut self.sum);
		for i in &g.nodes.interface {
			(&i.name, &i.kind, i.output).hash(&mut self.sum);
			self.value(&i.default);
		}
	}
	fn node(&mut self, n: &Node, values: bool) {
		(n.id, &n.kind, n.mute).hash(&mut self.sum);
		// names only show in warnings, but there they should be right
		n.name.hash(&mut self.sum);
		for l in [&n.inputs, &n.params] {
			for (k, v) in l {
				k.hash(&mut self.sum);
				if values || matches!(v, Value::Str(_) | Value::Ref(_) | Value::List(_)) {
					self.value(v);
				}
			}
		}
		match n.kind.as_str() {
			"scene_time" | "simulation_input" | "simulation_output" => self.time = true,
			"cursor_3d" | "active_camera" => {
				let s = self.doc.active_scene();
				s.cursor.location.to_array().map(f32::to_bits).hash(&mut self.sum);
				s.cursor.rotation.to_array().map(f32::to_bits).hash(&mut self.sum);
				s.camera.hash(&mut self.sum);
				self.time |= !s.markers.is_empty();
			}
			"group" => {
				self.group(n.group);
				n.group.hash(&mut self.sum);
			}
			_ => {}
		}
	}
	pub fn done(&self) -> u64 {
		self.sum.finish()
	}
}
