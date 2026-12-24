//! Hooks of the crates below: transforms for drivers, and the document following the playhead.
use crate::bones::{Rig, rig_of};
use glam::Mat4;
use parking_lot::Mutex;
use r3d_anim::Plan;
use r3d_anim::plan::Transforms;
use r3d_core::*;
use r3d_eval::World;
use std::sync::Arc;

/// Transforms that drivers read, constraints and poses included.
struct Seen {
	doc: Document,
	world: World,
}
impl Seen {
	fn bone_at(&self, o: Id<Object>, b: &str) -> Option<(Arc<Rig>, usize, &[Mat4])> {
		let rig = rig_of(&self.doc, self.doc.objects.get(o)?.data_id()?)?;
		let i = rig.bone(b)?;
		Some((rig, i, &self.world.poses.get(&o)?.bones))
	}
}
impl Transforms for Seen {
	fn object(&self, id: Id<Object>) -> Mat4 {
		self.world.matrix(id)
	}
	fn bone(&self, id: Id<Object>, name: &str) -> Option<Mat4> {
		let (_, i, p) = self.bone_at(id, name)?;
		Some(self.world.matrix(id) * p[i])
	}
	fn local(&self, id: Id<Object>, bone: Option<&str>) -> Option<Mat4> {
		match bone {
			Some(b) => {
				let (rig, i, p) = self.bone_at(id, b)?;
				Some(crate::solve::inverse(&rig, p, i, p[i]))
			}
			None => Some(crate::constraint::parent_space(&self.world, self.doc.objects.get(id)?).inverse() * self.world.matrix(id)),
		}
	}
}
static PLAN: Mutex<Option<Arc<Plan>>> = Mutex::new(None);
/// Plan of a document, made again only when its animation has changed.
pub fn plan_of(doc: &Document) -> Arc<Plan> {
	let mut k = PLAN.lock();
	if let Some(p) = k.as_ref().filter(|p| p.fits(doc)) {
		return p.clone();
	}
	let p = Arc::new(Plan::new(doc));
	*k = Some(p.clone());
	p
}
pub fn register() {
	r3d_anim::plan::register_transforms(|d| Box::new(Seen { world: World::new(d), doc: d.clone() }));
	r3d_core::session::register_frame_hook(|d| {
		let p = plan_of(d);
		if !p.is_empty() {
			let t = d.active_scene().frame;
			p.apply(d, t);
		}
	});
	r3d_core::session::register_change_hook(|d| {
		if !d.animated().iter().any(|r| !d.anim(*r).unwrap().drivers.is_empty()) {
			return;
		}
		let p = plan_of(d);
		p.follow(d, d.active_scene().frame);
	});
}
