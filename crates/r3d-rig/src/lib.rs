//! Bones, constraints, skinning, and the commands that animate things.
pub mod bone_edit;
pub mod bones;
pub mod bvh;
pub mod cmd;
pub mod constraint;
pub mod fit;
pub mod grid;
pub mod ik;
pub mod keys;
pub mod live;
pub mod names;
pub mod path;
pub mod skin;
pub mod solve;
pub mod weights;

pub use cmd::register;

/// Constraints, the armature modifier and the pose of armatures. Safe to call twice.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		r3d_geom::init();
		r3d_anim::curve::register_defs();
		constraint::register_all();
		skin::register();
		r3d_eval::register_pose(solve::solve);
		live::register();
		cmd::register_renamers();
	});
}

#[cfg(test)]
pub(crate) mod testing {
	use glam::Vec3;
	use r3d_core::*;
	/// An armature object of bones given as name, parent, head, tail. A bone that starts at its parent's tail is connected.
	pub fn arm(list: &[(&str, &str, Vec3, Vec3)]) -> (Document, Id<Object>) {
		super::init();
		let mut d = Document::new();
		let bones: Vec<Bone> = list
			.iter()
			.map(|(n, p, h, t)| Bone { name: n.to_string(), parent: p.to_string(), head: *h, tail: *t, connected: list.iter().any(|b| b.0 == *p && b.3 == *h), ..Default::default() })
			.collect();
		let a = d.armatures.add(Armature { bones, ..Default::default() });
		let o = d.spawn(Object::new("Rig", Some(a.into())), None);
		(d, o)
	}
	pub fn con(kind: &str, target: Id<Object>, sub: &str, params: &[(&str, Value)]) -> Constraint {
		Constraint { name: kind.into(), kind: kind.into(), target, subtarget: sub.into(), params: params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), ..Default::default() }
	}
	pub fn pose<'a>(d: &'a mut Document, o: Id<Object>, bone: &str) -> &'a mut PoseBone {
		d.objects.get_mut(o).unwrap().pose.entry(bone.into()).or_default()
	}
	pub fn empty(d: &mut Document, name: &str, at: Vec3) -> Id<Object> {
		d.spawn(Object { location: at, ..Object::new(name, None) }, None)
	}
}
