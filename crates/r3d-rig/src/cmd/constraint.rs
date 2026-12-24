//! Setting constraints up.
use super::pose::{constraint, put_constraint};
use super::{armature, need_armature};
use crate::constraint::{child_inverse, parent_space, seen, value_matrix};
use crate::keys::{self, How, Slot};
use crate::path;
use anyhow::{Result, anyhow, bail};
use glam::Mat4;
use r3d_anim::edit;
use r3d_core::*;
use r3d_eval::World;
use serde_json::{Value as Json, json};

params! {
	One {
		/// Object. Default: the active one
		object: String,
		/// Bone of the object, when the constraint is on a bone
		bone: String,
		/// Constraint. Default: the last one that fits
		name: String,
	}
	Copy {
		/// Object with the constraints. Default: the active one
		object: String,
		/// Bone with the constraints. Default: the active bone in pose mode
		bone: String,
		/// Only this constraint
		name: String,
		/// Objects that get them. Default: the other selected ones
		objects: Vec<String>,
		/// Bones that get them. Default in pose mode: the other selected ones
		bones: Vec<String>,
	}
	Clear {
		/// Objects. Default: the selected ones
		objects: Vec<String>,
		/// Bones of the first object. Default in pose mode: the selected ones
		bones: Vec<String>,
		/// Leave them where the constraints put them
		keep_transform: bool,
	}
	WithTargets {
		/// Kind of constraint
		kind: String = "copy_transforms".into(),
		/// Object that is given the constraint. Default: the active one
		object: String,
		/// Bone that is given the constraint. Default: the active bone in pose mode
		bone: String,
		/// Objects to follow. Default: the other selected ones
		targets: Vec<String>,
	}
	SwitchParent {
		/// Object. Default: the active one
		object: String,
		/// Bone of the object. Default: the active bone in pose mode
		bone: String,
		/// Object to hang on from now on; `-` = let go
		target: String = "-".into(),
		/// Bone of the target
		subtarget: String,
		/// Frame of the change. Default: the present one
		frame: Option<f64>,
	}
	FollowPath {
		/// Objects. Default: the selected ones without the curve
		objects: Vec<String>,
		/// Curve object. Default: the selected curve
		curve: String,
		/// Frames for the whole way; 0 = no motion, set `offset_factor` yourself
		frames: f64 = 100.0,
		/// First frame. Default: of the scene
		start: Option<f64>,
		/// Place on the curve at the first frame, 0 to 1
		offset: f64,
		/// Several objects spread over this part of the curve
		spread: f64,
		/// Turn with the curve
		follow: bool = true,
		/// Axis that points ahead: x | y | z | -x | -y | -z. Default: -z for cameras, else y
		forward: String,
		/// Axis that points up. Default: y for cameras, else z
		up: String,
		/// The motion starts over for ever
		cyclic: bool,
	}
	Track {
		/// Objects. Default: the selected ones without the target
		objects: Vec<String>,
		/// Object to look at. Default: the active one
		target: String,
		/// Bone of the target
		subtarget: String,
		/// track_to | damped_track | locked_track
		kind: String = "track_to".into(),
		/// Axis that points at the target. Default: -z for cameras and lights, else -y, the front
		axis: String,
	}
	ToBone {
		/// Objects. Default: the selected ones that are not the armature
		objects: Vec<String>,
		/// Armature object. Default: the active one
		armature: String,
		/// Bone. Default: the active one
		bone: String,
		/// Leave the objects where they are
		keep_transform: bool = true,
	}
	Targets {
		/// Objects. Default: the selected ones
		objects: Vec<String>,
	}
}
/// Object and bone a command is about; in pose mode the active bone when none is named.
fn owner(s: &Session, object: &str, bone: &str) -> Result<(Id<Object>, String)> {
	let o = s.object(object)?;
	let mut b = bone.to_string();
	if b.is_empty() && object.is_empty() && s.mode == Mode::Pose {
		b = armature(s, "").map(|a| s.doc.armatures.get(a.1).unwrap().active_bone.clone()).unwrap_or_default();
		if b.is_empty() {
			bail!("there is no active bone");
		}
	}
	if !b.is_empty() && !keys::bone_names(&s.doc, o).contains(&b) {
		bail!("no bone '{b}' in '{}'", s.doc.objects.get(o).unwrap().name);
	}
	Ok((o, b))
}
fn stack<'a>(doc: &'a Document, o: Id<Object>, bone: &str) -> &'a [Constraint] {
	let x = doc.objects.get(o).unwrap();
	if bone.is_empty() { &x.constraints } else { x.pose.get(bone).map_or(&[], |p| &p.constraints) }
}
fn stack_mut<'a>(doc: &'a mut Document, o: Id<Object>, bone: &str) -> &'a mut Vec<Constraint> {
	let x = doc.objects.get_mut(o).unwrap();
	if bone.is_empty() { &mut x.constraints } else { &mut x.pose.entry(bone.into()).or_default().constraints }
}
fn find(s: &Session, o: Id<Object>, bone: &str, name: &str, kind: &str) -> Result<usize> {
	let l = stack(&s.doc, o, bone);
	let at = |c: &&Constraint| (kind.is_empty() || c.kind == kind) && (name.is_empty() || c.name == name);
	l.iter().rposition(|c| at(&c)).ok_or_else(|| {
		let what = if kind.is_empty() { "constraint" } else { "Child Of constraint" };
		if name.is_empty() { anyhow!("there is no {what} here") } else { anyhow!("no {what} '{name}'; there are {}", l.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")) }
	})
}
/// Put an object or a bone at a world matrix through its own channels.
fn put_world(s: &mut Session, o: Id<Object>, bone: &str, m: Mat4) -> Result<()> {
	let w = World::new(&s.doc);
	if bone.is_empty() {
		let p = parent_space(&w, s.doc.objects.get(o).unwrap());
		s.doc.objects.get_mut(o).unwrap().set_basis(p.inverse() * m);
		return Ok(());
	}
	let (_, arm) = armature(s, &s.doc.objects.get(o).unwrap().name.clone())?;
	let rig = super::rig(s, arm)?;
	let l = crate::solve::inverse(&rig, &w.poses[&o].bones, rig.bone(bone).unwrap(), w.matrix(o).inverse() * m);
	super::pose::store(s, o, &[(bone.into(), l)])?;
	Ok(())
}
/// World matrix as it is seen.
fn visual(w: &World, o: Id<Object>, bone: &str) -> Mat4 {
	let m = w.matrix(o);
	if bone.is_empty() { m } else { m * w.poses.get(&o).and_then(|p| p.get(bone)).copied().unwrap_or_default() }
}
fn slot(o: Id<Object>, bone: &str, name: &str) -> Slot {
	let head = if bone.is_empty() { String::new() } else { format!("pose/{}/", reflect::seg(bone)) };
	Slot { of: o.into(), path: format!("{head}constraints/{}/influence", reflect::seg(name)) }
}
/// From one parent to another at a frame, without a jump.
fn switch(s: &mut Session, a: SwitchParent) -> Result<Json> {
	let (o, bone) = owner(s, &a.object, &a.bone)?;
	let f = a.frame.unwrap_or(s.doc.active_scene().frame);
	s.go_to_frame(f);
	let w = World::new(&s.doc);
	let now = visual(&w, o, &bone);
	let let_go = a.target == "-" || a.target.is_empty();
	let key = |s: &mut Session, name: &str, before: f64, after: f64| -> Result<()> {
		let x = slot(o, &bone, name);
		let how = |frame| How { frame, interp: Some(Interp::Constant), ..Default::default() };
		if keys::own_action(&mut s.doc, o.into()).ok().and_then(|a| s.doc.actions.get(a)).is_none_or(|a| !a.curves.iter().any(|c| c.path == x.path)) {
			keys::put(&mut s.doc, &[(x.clone(), before)], &how(f - 1.0))?;
		}
		keys::put(&mut s.doc, &[(x, after)], &how(f))?;
		Ok(())
	};
	let mut new = String::new();
	if !let_go {
		let t = s.object(&a.target)?;
		if t == o && (bone.is_empty() || a.subtarget.is_empty() || a.subtarget == bone) {
			bail!("it cannot hang on itself");
		}
		if !a.subtarget.is_empty() && !keys::bone_names(&s.doc, t).contains(&a.subtarget) {
			bail!("no bone '{}' in '{}'", a.subtarget, a.target);
		}
		let mut c = constraint(&s.doc, "child_of", t, &a.subtarget, &[]);
		c.name = format!("{}{}", s.doc.objects.get(t).unwrap().name, if a.subtarget.is_empty() { String::new() } else { format!(" {}", a.subtarget) });
		let inv = seen(&s.doc, &w, o, &bone, &c, |c, own| child_inverse(c, own, now)).flatten().ok_or_else(|| anyhow!("the target has no size, nothing can hang on it"))?;
		c.params.insert("inverse".into(), value_matrix(inv));
		new = put_constraint(&mut s.doc, o, &bone, c);
	}
	let old: Vec<String> = stack(&s.doc, o, &bone).iter().filter(|c| c.kind == "child_of" && c.name != new && c.influence > 0.0).map(|c| c.name.clone()).collect();
	if let_go && old.is_empty() {
		bail!("it hangs on nothing; there is no Child Of constraint to let go of");
	}
	if let_go {
		// from here on its own channels say where it is
		let who = [keys::Who { object: o, bones: (!bone.is_empty()).then(|| vec![bone.clone()]) }];
		let l: Vec<(Slot, f64)> = keys::set_slots(&s.doc, "loc_rot_scale", &who)?.into_iter().filter_map(|(x, _)| Some((x.clone(), keys::value_of(&s.doc, &x)?))).collect();
		let how = |frame| How { frame, interp: Some(Interp::Constant), ..Default::default() };
		keys::put(&mut s.doc, &l, &how(f - 1.0))?;
		for n in &old {
			let i = find(s, o, &bone, n, "")?;
			stack_mut(&mut s.doc, o, &bone)[i].influence = 0.0;
		}
		put_world(s, o, &bone, now)?;
		let l: Vec<(Slot, f64)> = l.into_iter().filter_map(|(x, _)| Some((x.clone(), keys::value_of(&s.doc, &x)?))).collect();
		keys::put(&mut s.doc, &l, &How { frame: f, ..Default::default() })?;
	}
	for n in &old {
		key(s, n, 1.0, 0.0)?;
	}
	if !new.is_empty() {
		key(s, &new, 0.0, 1.0)?;
	}
	s.go_to_frame(f);
	Ok(json!({ "constraint": new, "released": old }))
}
fn is_aimed(doc: &Document, o: Id<Object>) -> bool {
	doc.objects.get(o).and_then(|o| o.data).is_some_and(|d| matches!(d.kind, DataKind::Camera | DataKind::Light))
}
fn follow(s: &mut Session, a: FollowPath) -> Result<Json> {
	let is_curve = |s: &Session, o: Id<Object>| s.doc.objects.get(o).is_some_and(|o| o.data_id::<Curve>().is_some());
	let c = if a.curve.is_empty() { s.doc.selected().into_iter().find(|o| is_curve(s, *o)).ok_or_else(|| anyhow!("select a curve too, or name it with `curve`"))? } else { s.object(&a.curve)? };
	if !is_curve(s, c) || path::path_of(&s.doc, s.doc.objects.get(c).unwrap().data_id().unwrap()).is_none() {
		bail!("'{}' is not a curve with a length", s.doc.objects.get(c).unwrap().name);
	}
	let l: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|o| *o != c).collect();
	if l.is_empty() {
		bail!("select the objects that should move along the curve");
	}
	let start = a.start.unwrap_or(s.doc.active_scene().frame_start as f64);
	let mut out = Vec::new();
	for (i, o) in l.iter().enumerate() {
		let aimed = is_aimed(&s.doc, *o);
		let pick = |v: &str, cam: &str, other: &str| if !v.is_empty() { v.to_string() } else if aimed { cam.into() } else { other.into() };
		let (fw, up) = (pick(&a.forward, "-z", "y"), pick(&a.up, "y", "z"));
		if crate::constraint::axis(&fw).0 == crate::constraint::axis(&up).0 {
			bail!("forward and up cannot be the same axis");
		}
		let from = a.offset + if l.len() > 1 { a.spread * i as f64 / (l.len() - 1) as f64 } else { 0.0 };
		let con = constraint(&s.doc, "follow_path", c, "", &[("use_curve_follow", a.follow.into()), ("forward_axis", fw.as_str().into()), ("up_axis", up.as_str().into()), ("offset_factor", from.into()), ("use_cyclic", a.cyclic.into())]);
		// its own location counts from the curve: it sits on it
		s.doc.objects.get_mut(*o).unwrap().location = glam::Vec3::ZERO;
		let name = put_constraint(&mut s.doc, *o, "", con);
		if a.frames > 0.0 {
			let x = Slot { of: (*o).into(), path: format!("constraints/{}/params/offset_factor", reflect::seg(&name)) };
			for (f, v) in [(start, from), (start + a.frames, from + 1.0)] {
				keys::put(&mut s.doc, &[(x.clone(), v)], &How { frame: f, interp: Some(Interp::Linear), ..Default::default() })?;
			}
			if a.cyclic {
				let id = s.doc.objects.get(*o).unwrap().anim.action;
				let act = s.doc.actions.get_mut(id).unwrap();
				edit::make_cyclic(act.curves.iter_mut().find(|k| k.path == x.path).unwrap(), false);
			}
		}
		out.push(json!({ "object": s.doc.objects.get(*o).unwrap().name, "constraint": name }));
	}
	keys::refresh(&mut s.doc, l.into_iter().map(DataRef::from));
	Ok(json!(out))
}
fn track(s: &mut Session, a: Track) -> Result<Json> {
	let t = s.object(&a.target)?;
	let l: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|o| *o != t).collect();
	if l.is_empty() {
		bail!("select the objects that should look at '{}'", s.doc.objects.get(t).unwrap().name);
	}
	if !matches!(a.kind.as_str(), "track_to" | "damped_track" | "locked_track") {
		bail!("kind: '{}' is not one of track_to, damped_track, locked_track", a.kind);
	}
	let mut out = Vec::new();
	for o in &l {
		let aimed = is_aimed(&s.doc, *o);
		let axis = if !a.axis.is_empty() { a.axis.clone() } else if aimed { "-z".into() } else { "-y".into() };
		let k = crate::constraint::axis(&axis).0;
		let up = if aimed && k != 1 { "y" } else if k != 2 { "z" } else { "y" };
		let mut p: Vec<(&str, Value)> = vec![("track_axis", axis.as_str().into())];
		match a.kind.as_str() {
			"track_to" => p.push(("up_axis", up.into())),
			"locked_track" => p.push(("lock_axis", up.into())),
			_ => {}
		}
		let c = constraint(&s.doc, &a.kind, t, &a.subtarget, &p);
		out.push(json!({ "object": s.doc.objects.get(*o).unwrap().name, "constraint": put_constraint(&mut s.doc, *o, "", c) }));
	}
	Ok(json!(out))
}
fn to_bone(s: &mut Session, a: ToBone) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let bone = if a.bone.is_empty() { s.doc.armatures.get(arm).unwrap().active_bone.clone() } else { a.bone.clone() };
	if s.doc.armatures.get(arm).unwrap().bone(&bone).is_none() {
		bail!("{}", if bone.is_empty() { "there is no active bone; name one with `bone`".into() } else { format!("no bone '{bone}'") });
	}
	let l: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|x| *x != o).collect();
	if l.is_empty() {
		bail!("select the objects that should hang on the bone");
	}
	for &x in &l {
		let mut p = o;
		while let Some(q) = s.doc.objects.get(p) {
			if p == x {
				bail!("'{}' already carries the armature", q.name);
			}
			p = q.parent;
		}
	}
	let w = World::new(&s.doc);
	let seen: Vec<Mat4> = l.iter().map(|x| w.matrix(*x)).collect();
	let m = w.matrix(o) * w.poses[&o].get(&bone).copied().unwrap_or_default();
	for (x, now) in l.iter().zip(seen) {
		let c = s.doc.objects.get(*x).unwrap();
		// constraints of its own come after the parent
		let free = parent_space(&w, c) * c.basis();
		let c = s.doc.objects.get_mut(*x).unwrap();
		(c.parent, c.parent_bone, c.parent_inverse) = (o, bone.clone(), Mat4::IDENTITY);
		if a.keep_transform {
			let at = if c.constraints.is_empty() { now } else { free };
			c.parent_inverse = m.inverse();
			c.set_basis(at);
		}
	}
	Ok(json!({ "objects": l.len(), "bone": bone }))
}

pub fn register(r: &mut Registry) {
	r.add::<One, _, _>("constraint.set_inverse", "Set Inverse", "Let a Child Of constraint keep its owner where it would be without it.", |s, a| {
		let (o, b) = owner(s, &a.object, &a.bone)?;
		let i = find(s, o, &b, &a.name, "child_of")?;
		let w = World::new(&s.doc);
		let c = stack(&s.doc, o, &b)[i].clone();
		let inv = seen(&s.doc, &w, o, &b, &c, |c, own| child_inverse(c, own, own)).flatten().ok_or_else(|| anyhow!("the constraint has no target"))?;
		stack_mut(&mut s.doc, o, &b)[i].params.insert("inverse".into(), value_matrix(inv));
		Ok(json!({ "constraint": c.name }))
	})
	.menu("Object/Constraints");
	r.add::<One, _, _>("constraint.clear_inverse", "Clear Inverse", "Let the owner of a Child Of constraint jump to its target.", |s, a| {
		let (o, b) = owner(s, &a.object, &a.bone)?;
		let i = find(s, o, &b, &a.name, "child_of")?;
		stack_mut(&mut s.doc, o, &b)[i].params.insert("inverse".into(), value_matrix(Mat4::IDENTITY));
		Ok(())
	})
	.menu("Object/Constraints");
	r.add::<One, _, _>("constraint.apply", "Apply Constraint", "Write what a constraint does into the owner's own transform and take it off.", |s, a| {
		let (o, b) = owner(s, &a.object, &a.bone)?;
		let i = find(s, o, &b, &a.name, "")?;
		let c = stack(&s.doc, o, &b)[i].clone();
		let w = World::new(&s.doc);
		// the last one of the stack: what is seen; else its own effect on the free transform
		let m = if stack(&s.doc, o, &b).len() == 1 || matches!(c.kind.as_str(), "ik" | "spline_ik") { visual(&w, o, &b) } else { seen(&s.doc, &w, o, &b, &c, crate::constraint::apply).unwrap() };
		stack_mut(&mut s.doc, o, &b).remove(i);
		put_world(s, o, &b, m)?;
		Ok(json!({ "applied": c.name }))
	})
	.menu("Object/Constraints");
	r.add::<Copy, _, _>("constraint.copy", "Copy Constraints", "Give the constraints of the active object or bone to the other selected ones.", |s, a| {
		let (o, b) = owner(s, &a.object, &a.bone)?;
		let l: Vec<Constraint> = stack(&s.doc, o, &b).iter().filter(|c| a.name.is_empty() || c.name == a.name).cloned().collect();
		if l.is_empty() {
			bail!("there is no constraint to copy");
		}
		let mut to: Vec<(Id<Object>, String)> = Vec::new();
		if b.is_empty() || !a.objects.is_empty() {
			to.extend(s.targets(&a.objects)?.into_iter().filter(|x| *x != o).map(|x| (x, String::new())));
		} else {
			let (_, arm) = armature(s, &s.doc.objects.get(o).unwrap().name.clone())?;
			let rig = super::rig(s, arm)?;
			to.extend(super::pose::picked(s, o, &rig, &a.bones)?.into_iter().map(|i| (o, rig.names[i].clone())).filter(|x| x.1 != b));
		}
		if to.is_empty() {
			bail!("select others that should get the constraints");
		}
		for (x, n) in &to {
			l.iter().for_each(|c| drop(put_constraint(&mut s.doc, *x, n, c.clone())));
		}
		Ok(json!({ "constraints": l.len(), "to": to.len() }))
	})
	.menu("Object/Constraints");
	r.add::<Clear, _, _>("constraint.clear", "Clear Constraints", "Take all constraints off objects or bones.", |s, a| {
		let who = keys::who(s, &a.objects, &a.bones)?;
		let w = World::new(&s.doc);
		let mut n = 0;
		for x in who {
			for b in x.bones.unwrap_or(vec![String::new()]) {
				let k = stack(&s.doc, x.object, &b).len();
				if k == 0 {
					continue;
				}
				n += k;
				let m = visual(&w, x.object, &b);
				stack_mut(&mut s.doc, x.object, &b).clear();
				if a.keep_transform {
					put_world(s, x.object, &b, m)?;
				}
			}
		}
		Ok(json!({ "constraints": n }))
	})
	.keys(&["object:Ctrl+Alt+C", "pose:Ctrl+Alt+C"])
	.menu("Object/Constraints");
	r.add::<WithTargets, _, _>("constraint.add_with_targets", "Add Constraint (with Targets)", "Put a constraint on the active object or bone that follows the other selected objects.", |s, a| {
		let (o, b) = owner(s, &a.object, &a.bone)?;
		let d = defs::def(DefKind::Constraint, &a.kind).ok_or_else(|| anyhow!("no constraint '{}'; there are {}", a.kind, defs::list(DefKind::Constraint).iter().map(|d| d.id.clone()).collect::<Vec<_>>().join(", ")))?;
		let l: Vec<Id<Object>> = s.targets(&a.targets)?.into_iter().filter(|x| *x != o).collect();
		let mut names = Vec::new();
		if l.is_empty() && s.mode == Mode::Pose && a.targets.is_empty() {
			// other bones of the same armature
			let subs: Vec<String> = s.doc.objects.get(o).unwrap().pose.iter().filter(|(n, p)| p.selected && **n != b).map(|p| p.0.clone()).collect();
			for n in subs {
				let c = constraint(&s.doc, &d.id, o, &n, &[]);
				names.push(put_constraint(&mut s.doc, o, &b, c));
			}
		}
		for t in l {
			let c = constraint(&s.doc, &d.id, t, "", &[]);
			names.push(put_constraint(&mut s.doc, o, &b, c));
		}
		if names.is_empty() {
			let c = constraint(&s.doc, &d.id, Id::NONE, "", &[]);
			names.push(put_constraint(&mut s.doc, o, &b, c));
		}
		Ok(json!({ "constraints": names }))
	})
	.keys(&["object:Ctrl+Shift+C", "pose:Ctrl+Shift+C"])
	.menu("Object/Constraints");
	r.add::<SwitchParent, _, _>("constraint.switch_parent", "Switch Parent", "From this frame on hang on something else, or on nothing, without a jump: a hand takes a sword and lets it go.", switch).menu("Object/Constraints");
	r.add::<FollowPath, _, _>("object.follow_path", "Follow Path", "Move objects along a curve in so many frames.", follow).menu("Object/Constraints");
	r.add::<Track, _, _>("object.track_to", "Track To", "Let objects look at another one, wherever it goes.", track).menu("Object/Constraints");
	r.add::<ToBone, _, _>("object.parent_to_bone", "Parent to Bone", "Hang objects on a bone.", to_bone).keys(&["pose:Ctrl+P"]).menu("Object/Parent").poll(need_armature);
	r.add::<Targets, _, _>("object.apply_visual", "Apply Visual Transform", "Write what the constraints do into the objects' own transforms. The constraints stay.", |s, a| {
		let l = s.targets(&a.objects)?;
		let w = World::new(&s.doc);
		for o in &l {
			put_world(s, *o, "", w.matrix(*o))?;
		}
		Ok(json!({ "objects": l.len() }))
	})
	.menu("Object/Apply");
}
