//! From paths, selections and keying sets to the numbers that get keys; and from filters to the keys that commands
//! change.
use crate::bones::rig_of;
use crate::solve;
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Quat, Vec3};
use r3d_anim::{edit, nla};
use r3d_core::reflect::{seg, split, walk};
use r3d_core::*;
use r3d_eval::World;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};

/// One number that can have a curve.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
	pub of: DataRef,
	pub path: String,
}

/// A path in the one form curves use: names instead of numbers where list entries have names, numbers for the
/// components of vectors.
pub fn canon(doc: &Document, of: DataRef, p: &[String]) -> String {
	let mut out: Vec<String> = Vec::with_capacity(p.len());
	let mut cur = doc.block(of);
	for s in p {
		let kind = cur.map(|c| c.kind());
		let next = cur.and_then(|c| c.child(s));
		out.push(match kind {
			Some(PropKind::Vec(_) | PropKind::Quat) => match s.as_str() {
				"x" => "0".into(),
				"y" => "1".into(),
				"z" => "2".into(),
				"w" => "3".into(),
				s => s.into(),
			},
			Some(PropKind::List) if s.parse::<usize>().is_ok() => match next.and_then(|n| n.child("name")).map(|n| n.value()) {
				// a name that is a number, or that two entries share, would lead elsewhere
				Some(Value::Str(n)) if !n.is_empty() && n.parse::<usize>().is_err() && cur.unwrap().child(&n).map(|c| c as *const dyn Reflect as *const u8) == next.map(|c| c as *const dyn Reflect as *const u8) => seg(&n),
				_ => s.clone(),
			},
			_ => seg(s),
		});
		cur = next;
	}
	// a bone that has no pose yet
	if cur.is_none() && p.len() > 3 && p[0] == "pose" {
		let last = out.pop().unwrap();
		out.push(match last.as_str() {
			"x" => "0".into(),
			"y" => "1".into(),
			"z" => "2".into(),
			"w" => "3".into(),
			_ => last,
		});
	}
	out.join("/")
}
/// What a property is as a number; choices count from 0.
pub fn number(p: &dyn Reflect) -> Option<f64> {
	match (p.kind(), p.value()) {
		(PropKind::Enum(o), Value::Str(s)) => o.iter().position(|x| x.0 == s).map(|i| i as f64),
		(_, Value::Str(_) | Value::Vec2(_) | Value::Vec3(_) | Value::Vec4(_)) => None,
		(_, v) => v.as_f64(),
	}
}
fn whole(p: &dyn Reflect) -> bool {
	matches!(p.kind(), PropKind::Bool | PropKind::Int | PropKind::Enum(_)) || matches!(p.value(), Value::Bool(_) | Value::Int(_))
}
/// Numbers below a path; `*` in it stands for anything.
pub fn slots(doc: &Document, path: &str) -> Result<Vec<Slot>> {
	if path.contains('*') {
		let mut out = Vec::new();
		for p in spread(doc, path) {
			out.extend(slots(doc, &p)?);
		}
		if out.is_empty() {
			bail!("nothing fits '{path}'");
		}
		return Ok(out);
	}
	let (of, p) = doc.resolve(path)?;
	if p.is_empty() {
		bail!("'{path}' is a whole {}: name one of its properties, such as {path}/location", format!("{:?}", of.kind).to_lowercase());
	}
	if doc.anim(of).is_none() {
		bail!("{} cannot be animated", of.kind.root());
	}
	let rest = PoseBone::default();
	let block = doc.block(of).unwrap();
	let v: &dyn Reflect = match walk(block, &p) {
		Ok(v) => v,
		Err(_) if of.kind == DataKind::Object && p.len() > 2 && p[0] == "pose" && bone_exists(doc, of, &p[1]) => walk(&rest, &p[2..])?,
		// a parameter that still has its default
		Err(e) => match doc.describe(&path[..path.rfind('/').unwrap_or(0)]).ok().and_then(|l| l.into_iter().find(|i| i.name == *p.last().unwrap())) {
			Some(i) if matches!(i.kind, PropKind::Float | PropKind::Int | PropKind::Bool) => return Ok(vec![Slot { of, path: canon(doc, of, &p) }]),
			_ => return Err(e.into()),
		},
	};
	let base = canon(doc, of, &p);
	let n = match (v.kind(), v.value()) {
		(PropKind::Vec(n), _) => n as usize,
		(PropKind::Quat, _) | (_, Value::Vec4(_)) => 4,
		(_, Value::Vec2(_)) => 2,
		(_, Value::Vec3(_)) => 3,
		(PropKind::Struct | PropKind::Map | PropKind::List, _) => bail!("'{path}' holds several properties: {}", v.fields().iter().map(|f| f.name.as_str()).take(20).collect::<Vec<_>>().join(", ")),
		_ if number(v).is_some() => return Ok(vec![Slot { of, path: base }]),
		(k, _) => bail!("'{path}' is a {} and cannot be animated", k.name()),
	};
	Ok((0..n).map(|i| Slot { of, path: format!("{base}/{i}") }).collect())
}
fn bone_exists(doc: &Document, of: DataRef, bone: &str) -> bool {
	of.id::<Object>().and_then(|o| doc.objects.get(o)).and_then(Object::data_id::<Armature>).and_then(|a| doc.armatures.get(a)).is_some_and(|a| a.bone(bone).is_some())
}
fn spread(doc: &Document, path: &str) -> Vec<String> {
	let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
	let mut done: Vec<String> = vec![String::new()];
	for (i, s) in segs.iter().enumerate() {
		let mut next = Vec::new();
		for d in &done {
			if !s.contains('*') {
				next.push(if d.is_empty() { s.to_string() } else { format!("{d}/{s}") });
				continue;
			}
			let names: Vec<String> = if i == 1 {
				DataKind::from_root(segs[0]).map(|k| doc.names(k)).unwrap_or_default()
			} else if segs[i - 1] == "pose" {
				doc.resolve(d.trim_end_matches("/pose")).ok().and_then(|r| r.0.id::<Object>()).map(|o| bone_names(doc, o)).unwrap_or_default()
			} else {
				doc.prop(d).map(|p| p.fields().into_iter().map(|f| f.name).collect()).unwrap_or_default()
			};
			next.extend(names.iter().filter(|n| commands::wild(s, n)).map(|n| format!("{d}/{}", seg(n))));
		}
		done = next;
	}
	done
}
pub fn bone_names(doc: &Document, o: Id<Object>) -> Vec<String> {
	doc.objects.get(o).and_then(Object::data_id::<Armature>).and_then(|a| doc.armatures.get(a)).map(|a| a.bones.iter().map(|b| b.name.clone()).collect()).unwrap_or_default()
}
/// Present value of a slot.
pub fn value_of(doc: &Document, s: &Slot) -> Option<f64> {
	let p = split(&s.path);
	match walk(doc.block(s.of)?, &p) {
		Ok(v) => number(v),
		Err(_) if p.len() > 2 && p[0] == "pose" => number(walk(&PoseBone::default(), &p[2..]).ok()?),
		// the default of a parameter
		Err(_) => {
			let head = format!("{}/{}", doc.path_of(s.of), s.path);
			let (up, last) = head.rsplit_once('/')?;
			let kind = doc.get_value(&format!("{}/kind", up.rsplit_once('/')?.0)).ok()?;
			let kind = kind.as_str()?.to_string();
			[defs::DefKind::Constraint, defs::DefKind::Modifier, defs::DefKind::Physics, defs::DefKind::Node, defs::DefKind::FModifier].iter().filter_map(|k| defs::def(*k, &kind)).find_map(|d| d.prop(last).map(|p| p.default.clone())).and_then(|v| v.as_f64())
		}
	}
}

// ---- keying sets

/// Property that holds the rotation, by the rotation mode.
pub fn rotation_name(m: RotationMode) -> &'static str {
	match m {
		RotationMode::Quaternion => "rotation_quaternion",
		RotationMode::AxisAngle => "rotation_axis_angle",
		_ => "rotation_euler",
	}
}
pub const SETS: &[(&str, &str)] = &[
	("location", "Location"),
	("rotation", "Rotation"),
	("scale", "Scale"),
	("loc_rot", "Location & Rotation"),
	("loc_scale", "Location & Scale"),
	("rot_scale", "Rotation & Scale"),
	("loc_rot_scale", "Location, Rotation & Scale"),
	("visual_location", "Visual Location: where it is, constraints included"),
	("visual_rotation", "Visual Rotation"),
	("visual_scale", "Visual Scale"),
	("visual_loc_rot", "Visual Location & Rotation"),
	("visual_loc_rot_scale", "Visual Location, Rotation & Scale"),
	("available", "Available: every property that has a curve"),
	("whole_character", "Whole Character: all bones"),
	("bendy", "Bendy bone handles"),
	("shape_keys", "Shape key values"),
];
/// Who gets keys: objects, or bones of one armature object.
pub struct Who {
	pub object: Id<Object>,
	pub bones: Option<Vec<String>>,
}
/// Named things, else the selected bones in pose mode, else the selected objects.
pub fn who(s: &Session, objects: &[String], bones: &[String]) -> Result<Vec<Who>> {
	if !bones.is_empty() || (objects.is_empty() && s.mode == Mode::Pose) {
		let o = match objects.first() {
			Some(n) => s.object(n)?,
			None => s.active()?,
		};
		let all = bone_names(&s.doc, o);
		if all.is_empty() {
			bail!("'{}' is not an armature with bones", s.doc.objects.get(o).unwrap().name);
		}
		let l: Vec<String> = if bones.is_empty() { all.into_iter().filter(|b| s.doc.objects.get(o).unwrap().pose.get(b).is_some_and(|p| p.selected)).collect() } else { pick_names(&all, bones)? };
		if l.is_empty() {
			bail!("no bone is selected");
		}
		return Ok(vec![Who { object: o, bones: Some(l) }]);
	}
	Ok(s.targets(objects)?.into_iter().map(|object| Who { object, bones: None }).collect())
}
/// Names by pattern, in their own order; a name that fits nothing is an error.
pub fn pick_names(all: &[String], want: &[String]) -> Result<Vec<String>> {
	for w in want {
		if !all.iter().any(|a| a == w || commands::wild(w, a)) {
			let near = all.iter().filter(|a| a.to_lowercase().contains(&w.to_lowercase().replace('*', ""))).take(5).cloned().collect::<Vec<_>>();
			bail!("no bone '{w}'{}", if near.is_empty() { format!("; there are {}{}", all.iter().take(12).cloned().collect::<Vec<_>>().join(", "), if all.len() > 12 { ", ..." } else { "" }) } else { format!("; did you mean {}?", near.join(", ")) });
		}
	}
	Ok(all.iter().filter(|a| want.iter().any(|w| *a == w || commands::wild(w, a))).cloned().collect())
}
/// Numbers of a keying set, with the values they should get when these are not the present ones.
pub fn set_slots(doc: &Document, set: &str, list: &[Who]) -> Result<Vec<(Slot, Option<f64>)>> {
	let mut out: Vec<(Slot, Option<f64>)> = Vec::new();
	if let Some(Value::List(l)) = custom_sets(doc).and_then(|m| m.get(set)) {
		for p in l.iter().filter_map(Value::as_str) {
			// a path without a root is meant for everything selected
			if doc.resolve(p).is_ok() || p.contains('*') {
				out.extend(slots(doc, p)?.into_iter().map(|s| (s, None)));
			} else {
				for w in list {
					let head = doc.path_of(w.object.into());
					match &w.bones {
						Some(b) => for b in b { out.extend(slots(doc, &format!("{head}/pose/{}/{p}", seg(b)))?.into_iter().map(|s| (s, None))); },
						None => out.extend(slots(doc, &format!("{head}/{p}"))?.into_iter().map(|s| (s, None))),
					}
				}
			}
		}
		return Ok(out);
	}
	let known = SETS.iter().any(|s| s.0 == set);
	if !known {
		bail!("no keying set '{set}'; there are {}", SETS.iter().map(|s| s.0.to_string()).chain(custom_sets(doc).into_iter().flat_map(|m| m.keys().cloned())).collect::<Vec<_>>().join(", "));
	}
	let visual = set.starts_with("visual");
	let has = |c: &str, long: &str| set.contains(c) || set.contains(long);
	let on = [has("loc", "location"), has("rot", "rotation"), set.contains("scale")];
	let world = visual.then(|| World::new(doc));
	for w in list {
		let of = DataRef::from(w.object);
		let o = doc.objects.get(w.object).ok_or_else(|| anyhow!("no such object"))?;
		match set {
			"available" => {
				let mut add = |of: DataRef| {
					let Some(a) = doc.anim(of).and_then(|a| doc.actions.get(a.action)) else { return };
					for c in &a.curves {
						let mine = w.bones.as_ref().is_none_or(|b| b.iter().any(|b| c.path.starts_with(&format!("pose/{}/", seg(b)))));
						if mine {
							out.push((Slot { of, path: c.path.clone() }, None));
						}
					}
				};
				add(of);
				if w.bones.is_none()
					&& let Some(d) = o.data
				{
					add(d);
				}
				continue;
			}
			"shape_keys" => {
				if let Some(d) = o.data.filter(|d| d.kind == DataKind::Mesh) {
					let m = doc.meshes.get(d.id().unwrap()).unwrap();
					out.extend(m.shape_keys.iter().skip(1).map(|k| (Slot { of: d, path: format!("shape_keys/{}/value", seg(&k.name)) }, None)));
				}
				continue;
			}
			_ => {}
		}
		let bones = if set == "whole_character" && w.bones.is_none() { Some(bone_names(doc, w.object)) } else { w.bones.clone() };
		let Some(bones) = bones else {
			if set == "bendy" {
				continue;
			}
			let name = rotation_name(o.rotation_mode);
			let vals = world.as_ref().map(|x| {
				let mut c = o.clone();
				c.set_basis(crate::constraint::parent_space(x, o).inverse() * x.matrix(w.object));
				(c.location, rotation_values(c.rotation_mode, c.rotation_euler, c.rotation_quaternion, c.rotation_axis_angle), c.scale)
			});
			push_set(&mut out, of, "", name, on, vals);
			continue;
		};
		let a = o.data_id::<Armature>().ok_or_else(|| anyhow!("'{}' is not an armature", o.name))?;
		let (rig, arm) = (rig_of(doc, a).unwrap(), doc.armatures.get(a).unwrap());
		for b in &bones {
			let head = format!("pose/{}/", seg(b));
			let rest = PoseBone::default();
			let p = o.pose.get(b).unwrap_or(&rest);
			let i = rig.bone(b).ok_or_else(|| anyhow!("no bone '{b}'"))?;
			if set == "bendy" {
				for (n, k) in [("bbone_curve_in", 2), ("bbone_curve_out", 2), ("bbone_ease_in", 0), ("bbone_ease_out", 0), ("bbone_roll_in", 0), ("bbone_roll_out", 0), ("bbone_scale_in", 0), ("bbone_scale_out", 0)] {
					if k == 0 { out.push((Slot { of, path: format!("{head}{n}") }, None)) } else { out.extend((0..k).map(|c| (Slot { of, path: format!("{head}{n}/{c}") }, None))) }
				}
				continue;
			}
			let mut on = if set == "whole_character" { [true; 3] } else { on };
			// a connected bone cannot leave its parent's tail
			on[0] &= !arm.bones[i].connected || set != "whole_character";
			let vals = world.as_ref().and_then(|x| x.poses.get(&w.object)).map(|x| {
				let (loc, r, s) = channels(p, solve::inverse(&rig, &x.bones, i, x.bones[i]));
				(loc, r, s)
			});
			push_set(&mut out, of, &head, rotation_name(p.rotation_mode), on, vals);
			if set == "whole_character" {
				out.extend(p.props.iter().filter(|v| v.1.as_f64().is_some()).map(|(k, _)| (Slot { of, path: format!("{head}props/{}", seg(k)) }, None)));
			}
		}
	}
	Ok(out)
}
fn rotation_values(m: RotationMode, e: Vec3, q: Quat, a: glam::Vec4) -> Vec<f32> {
	match m {
		RotationMode::Quaternion => q.to_array().to_vec(),
		RotationMode::AxisAngle => a.to_array().to_vec(),
		_ => e.to_array().to_vec(),
	}
}
/// A matrix as the channels of a bone, with the rotation in its own mode and near the present one.
pub fn channels(p: &PoseBone, m: Mat4) -> (Vec3, Vec<f32>, Vec3) {
	let mut c = p.clone();
	set_channels(&mut c, m);
	(c.location, rotation_values(c.rotation_mode, c.rotation_euler, c.rotation_quaternion, c.rotation_axis_angle), c.scale)
}
pub fn set_channels(p: &mut PoseBone, m: Mat4) {
	let mut o = Object { rotation_mode: p.rotation_mode, rotation_euler: p.rotation_euler, rotation_quaternion: p.rotation_quaternion, rotation_axis_angle: p.rotation_axis_angle, ..Default::default() };
	o.set_basis(m);
	o.rotation_euler = near_euler(p.rotation_euler, o.rotation_euler, p.rotation_mode);
	(p.location, p.rotation_euler, p.rotation_quaternion, p.rotation_axis_angle, p.scale) = (o.location, o.rotation_euler, o.rotation_quaternion, o.rotation_axis_angle, o.scale);
}
/// The axis that is turned second: the one that locks, and that tells the two sets of angles apart.
pub fn middle(m: RotationMode) -> usize {
	match m.as_str().as_bytes().get(1) {
		Some(b'x') => 0,
		Some(b'z') => 2,
		_ => 1,
	}
}
/// Of all angles for the same rotation the ones nearest to others: whole turns, and the second set every order has.
pub fn near_euler(old: Vec3, e: Vec3, m: RotationMode) -> Vec3 {
	use std::f32::consts::{PI, TAU};
	let k = middle(m);
	let close = |mut e: Vec3| {
		(0..3).for_each(|i| e[i] += ((old[i] - e[i]) / TAU).round() * TAU);
		e
	};
	let mut other = e + Vec3::splat(PI);
	other[k] = PI - e[k];
	let (a, b) = (close(e), close(other));
	if (b - old).abs().element_sum() < (a - old).abs().element_sum() - 1e-4 { b } else { a }
}
type Channels = (Vec3, Vec<f32>, Vec3);
fn push_set(out: &mut Vec<(Slot, Option<f64>)>, of: DataRef, head: &str, rot: &str, on: [bool; 3], v: Option<Channels>) {
	let n = if rot == "rotation_euler" { 3 } else { 4 };
	let mut add = |name: &str, n: usize, v: Option<Vec<f32>>| {
		for i in 0..n {
			out.push((Slot { of, path: format!("{head}{name}/{i}") }, v.as_ref().map(|v| v[i] as f64)));
		}
	};
	if on[0] {
		add("location", 3, v.as_ref().map(|v| v.0.to_array().to_vec()));
	}
	if on[1] {
		add(rot, n, v.as_ref().map(|v| v.1.clone()));
	}
	if on[2] {
		add("scale", 3, v.as_ref().map(|v| v.2.to_array().to_vec()));
	}
}
pub fn custom_sets(doc: &Document) -> Option<&PropMap> {
	match doc.active_scene().tools.extra.get("keying_sets") {
		Some(Value::Map(m)) => Some(m),
		_ => None,
	}
}

// ---- putting keys in

#[derive(Clone, Debug, Default)]
pub struct How {
	/// timeline frame
	pub frame: f64,
	pub interp: Option<Interp>,
	pub easing: Option<Easing>,
	pub handles: Option<HandleType>,
	pub kind: Option<KeyKind>,
	/// leave out keys that would change nothing
	pub needed: bool,
	/// only curves that exist
	pub available: bool,
	/// only over keys that exist
	pub replace: bool,
}
/// The action new keys of a datablock go into; made on demand.
pub fn own_action(doc: &mut Document, of: DataRef) -> Result<Id<Action>> {
	let a = doc.anim(of).ok_or_else(|| anyhow!("{} cannot be animated", of.kind.root()))?;
	if doc.actions.get(a.action).is_some() {
		return Ok(a.action);
	}
	let name = format!("{}Action", doc.name_of(of).unwrap_or(""));
	let id = doc.actions.add(Action { name, ..Default::default() });
	doc.anim_mut(of).unwrap().action = id;
	Ok(id)
}
fn group_of(path: &str) -> String {
	let p = split(path);
	match p.first().map(String::as_str) {
		Some("pose") if p.len() > 1 => p[1].clone(),
		Some("location" | "rotation_euler" | "rotation_quaternion" | "rotation_axis_angle" | "scale" | "delta_location" | "delta_rotation" | "delta_scale") => "Object Transforms".into(),
		Some("shape_keys") => "Shape Keys".into(),
		_ if p.len() > 1 => p[..p.len() - 1].iter().rev().find(|s| !matches!(s.as_str(), "params" | "inputs" | "0")).cloned().unwrap_or_default(),
		_ => String::new(),
	}
}
/// Insert keys; returns how many went in and on how many curves.
pub fn put(doc: &mut Document, list: &[(Slot, f64)], how: &How) -> Result<(usize, usize)> {
	let mut by: Vec<(DataRef, Vec<(&Slot, f64)>)> = Vec::new();
	let mut at: FxHashMap<DataRef, usize> = FxHashMap::default();
	for (s, v) in list {
		let i = *at.entry(s.of).or_insert_with(|| {
			by.push((s.of, Vec::new()));
			by.len() - 1
		});
		by[i].1.push((s, *v));
	}
	let (mut keys, mut curves) = (0, 0);
	for (of, mut l) in by {
		let id = match doc.anim(of) {
			Some(a) if doc.actions.get(a.action).is_some() => a.action,
			_ if how.available || how.replace => continue,
			_ => own_action(doc, of)?,
		};
		let anim = doc.anim(of).unwrap().clone();
		let frame = nla::action_frame(&anim, how.frame);
		if nla::tweaked(&anim).is_some() {
			under(doc, of, &anim, how.frame, &mut l);
		}
		let discrete: Vec<bool> = l.iter().map(|(s, _)| walk(doc.block(of).unwrap(), &split(&s.path)).is_ok_and(whole)).collect();
		let action = doc.actions.get_mut(id).unwrap();
		for ((s, v), whole) in l.iter().zip(discrete) {
			let old = action.curves.iter().position(|c| c.path == s.path);
			if old.is_none() && (how.available || how.replace) || old.is_some_and(|i| action.curves[i].locked || action.curves[i].samples.is_some()) {
				continue;
			}
			let i = old.unwrap_or_else(|| {
				action.curves.push(FCurve { path: s.path.clone(), group: group_of(&s.path), ..Default::default() });
				action.curves.len() - 1
			});
			let c = &mut action.curves[i];
			let here = edit::find(c, frame);
			if how.replace && here.is_none() || how.needed && here.is_none() && !c.keys.is_empty() && (r3d_anim::curve::eval(c, frame) - v).abs() < 1e-6 {
				continue;
			}
			// what the modifiers add comes on top again
			let k = edit::insert(c, frame, *v, how.interp.or((whole && here.is_none()).then_some(Interp::Constant)));
			if let Some(e) = how.easing {
				c.keys[k].easing = e;
			}
			if let Some(h) = how.handles {
				(c.keys[k].left_type, c.keys[k].right_type) = (h, h);
			}
			if let Some(t) = how.kind {
				c.keys[k].kind = t;
			}
			c.keys.iter_mut().enumerate().for_each(|(i, x)| (x.selected, x.selected_left, x.selected_right) = (i == k, i == k, i == k));
			r3d_anim::curve::update_handles(c);
			keys += 1;
			curves += 1;
		}
	}
	Ok((keys, curves))
}
/// One key per frame in place of what the curve had between the first and the last of them.
pub fn lay<'a>(doc: &'a mut Document, slot: &Slot, frames: &[f64], v: &[f64], interp: Interp) -> Result<&'a mut FCurve> {
	let id = own_action(doc, slot.of)?;
	let anim = doc.anim(slot.of).unwrap().clone();
	let at = |t: f64| nla::action_frame(&anim, t);
	let c = doc.actions.get_mut(id).unwrap().curve_mut(&slot.path);
	if c.group.is_empty() {
		c.group = group_of(&slot.path);
	}
	let (a, b) = (at(frames[0]), at(*frames.last().unwrap()));
	c.keys.retain(|k| k.frame < a.min(b) - edit::SAME || k.frame > a.max(b) + edit::SAME);
	c.samples = None;
	c.modifiers.clear();
	c.keys.extend(frames.iter().zip(v).map(|(t, v)| Keyframe { interp, ..Keyframe::new(at(*t), *v) }));
	c.keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
	r3d_anim::curve::update_handles(c);
	Ok(c)
}
/// The same for the channels of a bone; `rows` has its matrix (relative to parent and rest) at every frame. `set` has
/// `loc`, `rot` and `scale` in it for what is written. Angles go on from frame to frame without jumps.
pub fn lay_bone(doc: &mut Document, o: Id<Object>, bone: &str, frames: &[f64], rows: &[Mat4], set: &str, interp: Interp) -> Result<usize> {
	let mut last = doc.objects.get(o).unwrap().pose.get(bone).cloned().unwrap_or_default();
	let ch: Vec<Channels> = rows
		.iter()
		.map(|m| {
			let was = last.rotation_quaternion;
			set_channels(&mut last, *m);
			if last.rotation_quaternion.dot(was) < 0.0 {
				last.rotation_quaternion = -last.rotation_quaternion;
			}
			(last.location, rotation_values(last.rotation_mode, last.rotation_euler, last.rotation_quaternion, last.rotation_axis_angle), last.scale)
		})
		.collect();
	let mut out = Vec::new();
	push_set(&mut out, o.into(), &format!("pose/{}/", seg(bone)), rotation_name(last.rotation_mode), ["loc", "rot", "scale"].map(|k| set.contains(k)), None);
	ensure_pose(doc, &out.iter().map(|x| x.0.clone()).collect::<Vec<_>>());
	for (slot, _) in &out {
		let p = split(&slot.path);
		let i: usize = p[3].parse().unwrap();
		let v: Vec<f64> = ch.iter().map(|c| match p[2].as_str() {
			"location" => c.0[i],
			"scale" => c.2[i],
			_ => c.1[i],
		} as f64).collect();
		lay(doc, slot, frames, &v, interp)?;
	}
	Ok(out.len() * frames.len())
}
/// Keys go into a strip that is mixed with others: find the values that give the wanted ones in the end. The mix is a
/// straight line in the value of the strip, so two trials are enough.
fn under(doc: &Document, of: DataRef, anim: &AnimData, frame: f64, l: &mut [(&Slot, f64)]) {
	let trial = |v: f64| {
		let mut d = doc.clone();
		let a = d.actions.get_mut(anim.action).unwrap();
		for (s, _) in l.iter() {
			let c = a.curve_mut(&s.path);
			(c.keys, c.samples) = (vec![Keyframe::with(0.0, v, Interp::Constant)].into(), None);
			c.modifiers.clear();
		}
		let m = nla::Mix::new(&d, of, anim);
		let v = m.eval(frame);
		(m.paths, v)
	};
	let ((paths, a), (_, b)) = (trial(0.0), trial(1.0));
	for (s, v) in l.iter_mut() {
		// rotations are not added up number by number
		if s.path.contains("rotation_quaternion") {
			continue;
		}
		if let Some(i) = paths.iter().position(|p| *p == s.path)
			&& (b[i] - a[i]).abs() > 1e-6
			&& a[i].is_finite()
		{
			*v = (*v - a[i]) / (b[i] - a[i]);
		}
	}
}
/// Make sure the pose has an entry for every bone that is about to be written.
pub fn ensure_pose(doc: &mut Document, l: &[Slot]) {
	for s in l.iter().filter(|s| s.path.starts_with("pose/")) {
		let Some(b) = split(&s.path).get(1).cloned() else { continue };
		let Some(id) = s.of.id::<Object>() else { continue };
		if doc.objects.get(id).is_some_and(|o| !o.pose.contains_key(&b)) {
			doc.objects.get_mut(id).unwrap().pose.insert(b, PoseBone::default());
		}
	}
}
/// Does the present scene record what is transformed?
pub fn auto_on(doc: &Document) -> bool {
	doc.active_scene().tools.auto_keyframe
}
/// After a transform: with auto keying on, key the channels named by the set where they are no longer what the
/// animation says. Properties without any curve get one too, unless `replace` was asked for.
pub fn auto_key(doc: &mut Document, set: &str, list: &[Who]) -> Result<usize> {
	if !auto_on(doc) {
		return Ok(0);
	}
	let mode = doc.active_scene().tools.extra.get("auto_key_mode").and_then(Value::as_str).unwrap_or("add").to_string();
	let frame = doc.active_scene().frame;
	let l = set_slots(doc, set, list)?;
	let l: Vec<(Slot, f64)> = l.into_iter().filter_map(|(s, v)| Some((v.or_else(|| value_of(doc, &s))?, s))).map(|(v, s)| (s, v)).collect();
	Ok(put(doc, &l, &How { frame, available: mode == "replace", ..Default::default() })?.0)
}

// ---- finding keys

/// Which keys a command changes. With nothing given: the selected keys of the selected objects (in pose mode of the
/// selected bones), or of everything animated when nothing is selected.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Pick {
	/// Curves by property path, whole vectors and groups included: `objects/Cube/location`, `objects/Rig/pose/arm.L`, `objects/*/scale`
	pub paths: Vec<String>,
	/// All curves of these actions
	pub actions: Vec<String>,
	/// Only keys from this timeline frame on
	pub from: Option<f64>,
	/// Only keys up to this timeline frame
	pub to: Option<f64>,
	/// true: only selected keys, false: all. Default: selected ones when no paths, actions or frames are given
	pub selected: Option<bool>,
}
/// Keys of one curve. `slope` and `shift` take timeline frames into frames of the action.
#[derive(Clone, Debug)]
pub struct Found {
	pub of: DataRef,
	pub action: Id<Action>,
	pub curve: usize,
	pub keys: Vec<usize>,
	pub slope: f64,
	pub shift: f64,
}
impl Found {
	pub fn frame(&self, t: f64) -> f64 {
		t * self.slope + self.shift
	}
	/// Frames of the action as frames of the timeline.
	pub fn time(&self, f: f64) -> f64 {
		(f - self.shift) / self.slope
	}
}
/// Datablocks whose curves the dope sheet shows for the present selection.
pub fn shown(s: &Session) -> Vec<(DataRef, Option<Vec<String>>)> {
	let d = &s.doc;
	let mut out: Vec<(DataRef, Option<Vec<String>>)> = Vec::new();
	fn add(out: &mut Vec<(DataRef, Option<Vec<String>>)>, r: DataRef, b: Option<Vec<String>>) {
		if !out.iter().any(|x| x.0 == r) {
			out.push((r, b));
		}
	}
	let sel = if s.mode == Mode::Pose { s.active().map(|a| vec![a]).unwrap_or_default() } else { d.selected() };
	for id in sel {
		let o = d.objects.get(id).unwrap();
		let b: Vec<String> = o.pose.iter().filter(|p| p.1.selected).map(|p| p.0.clone()).collect();
		add(&mut out, id.into(), (s.mode == Mode::Pose && !b.is_empty()).then_some(b));
		if let Some(r) = o.data {
			add(&mut out, r, None);
		}
		(0..64).map_while(|i| d.material_in(o, i)).for_each(|m| add(&mut out, m.into(), None));
	}
	if out.is_empty() {
		d.animated().into_iter().for_each(|r| add(&mut out, r, None));
	} else {
		add(&mut out, d.scene.into(), None);
		let w = d.active_scene().world;
		if d.worlds.get(w).is_some() {
			add(&mut out, w.into(), None);
		}
	}
	out
}
/// Slope and shift that take timeline frames into frames of the action: more than one to one in tweak mode.
pub fn timing(a: &AnimData) -> (f64, f64) {
	if nla::tweaked(a).is_none() {
		return (1.0, 0.0);
	}
	let (i, k) = nla::tweaked(a).unwrap();
	let st = &a.nla[i].strips[k];
	// the straight line through the first repetition
	let s = if st.reversed { -1.0 } else { 1.0 } / st.scale.max(1e-9);
	(s, if st.reversed { st.action_end } else { st.action_start } - st.start * s)
}
/// Curves a filter names, whatever keys they have.
pub fn curves(s: &Session, p: &Pick) -> Result<Vec<Found>> {
	let d = &s.doc;
	let mut out: Vec<Found> = Vec::new();
	let mut have: FxHashSet<(Id<Action>, usize)> = FxHashSet::default();
	let mut add = |of: DataRef, action: Id<Action>, slope: f64, shift: f64, ok: &dyn Fn(&FCurve) -> bool| {
		let Some(a) = d.actions.get(action) else { return };
		for (i, c) in a.curves.iter().enumerate() {
			if ok(c) && have.insert((action, i)) {
				out.push(Found { of, action, curve: i, keys: Vec::new(), slope, shift });
			}
		}
	};
	// many paths at once come from the editors: whole curves are looked up, not searched
	let mut index: FxHashMap<Id<Action>, FxHashMap<&str, usize>> = FxHashMap::default();
	if p.paths.len() > 8 {
		for r in d.animated() {
			let id = d.anim(r).unwrap().action;
			if let Some(a) = d.actions.get(id) {
				index.entry(id).or_insert_with(|| a.curves.iter().enumerate().map(|(i, c)| (c.path.as_str(), i)).collect());
			}
		}
	}
	let mut roots_seen: FxHashMap<&str, Option<DataRef>> = FxHashMap::default();
	let mut direct: Vec<(DataRef, Id<Action>, usize, f64, f64)> = Vec::new();
	for n in &p.actions {
		let a = d.actions.find(n).ok_or_else(|| anyhow!("no action '{n}'"))?;
		let of = d.animated().into_iter().find(|r| d.anim(*r).is_some_and(|x| x.action == a)).unwrap_or(d.scene.into());
		let (k, h) = d.anim(of).filter(|x| x.action == a).map(timing).unwrap_or((1.0, 0.0));
		add(of, a, k, h, &|_| true);
	}
	for n in &p.paths {
		if !index.is_empty()
			&& let Some(i) = n.match_indices('/').nth(if n.starts_with("scene/") { 0 } else { 1 }).map(|x| x.0)
			&& let Some(r) = *roots_seen.entry(&n[..i]).or_insert_with(|| d.resolve(&n[..i]).ok().filter(|x| x.1.is_empty()).map(|x| x.0))
			&& let Some(a) = d.anim(r)
			&& let Some(c) = index.get(&a.action).and_then(|m| m.get(&n[i + 1..]))
		{
			let (k, h) = timing(a);
			direct.push((r, a.action, *c, k, h));
			continue;
		}
		// the datablocks first: every one the head of the path fits
		let segs: Vec<&str> = n.split('/').filter(|s| !s.is_empty()).collect();
		let mut any = false;
		let roots: Vec<(DataRef, String)> = if n.contains('*') && segs.len() > 1 && segs[0] != "scene" {
			let k = DataKind::from_root(segs[0]).ok_or_else(|| anyhow!("'{n}' does not start with scene or a kind of data such as objects"))?;
			d.refs(k).into_iter().filter(|r| commands::wild(segs[1], &seg(d.name_of(*r).unwrap_or("")))).map(|r| (r, segs[2..].join("/"))).collect()
		} else {
			// follow the path as far as it goes: a bone without a pose or a curve without its property is fine
			let mut l = Vec::new();
			for k in (1..=segs.len()).rev() {
				if let Ok((r, rest)) = d.resolve(&segs[..k].join("/")) {
					let mut q = rest;
					q.extend(split(&segs[k..].join("/")));
					l.push((r, canon(d, r, &q)));
					break;
				}
			}
			if l.is_empty() {
				d.resolve(n)?;
			}
			l
		};
		for (r, rest) in roots {
			let Some(a) = d.anim(r).filter(|a| a.action != Id::NONE) else { continue };
			any = true;
			let (k, h) = timing(a);
			let deep = format!("{rest}/");
			add(r, a.action, k, h, &|c| rest.is_empty() || c.path == rest || c.path.starts_with(&deep) || (rest.contains('*') && (commands::wild(&rest, &c.path) || commands::wild(&format!("{rest}/*"), &c.path))));
		}
		if !any {
			bail!("'{n}' is not animated");
		}
	}
	if p.actions.is_empty() && p.paths.is_empty() {
		for (r, bones) in shown(s) {
			let Some(a) = d.anim(r).filter(|a| a.action != Id::NONE) else { continue };
			let (k, h) = timing(a);
			add(r, a.action, k, h, &|c| bones.as_ref().is_none_or(|b| !c.path.starts_with("pose/") || split(&c.path).get(1).is_some_and(|n| b.contains(n))));
		}
	}
	for (of, action, curve, slope, shift) in direct {
		if have.insert((action, curve)) {
			out.push(Found { of, action, curve, keys: Vec::new(), slope, shift });
		}
	}
	Ok(out)
}
/// Keys a filter names; curves without any are left out.
pub fn keys(s: &Session, p: &Pick) -> Result<Vec<Found>> {
	find_keys(s, p, false)
}
/// Does the filter mean what is selected, not everything it names?
pub fn only_selected(p: &Pick) -> bool {
	p.selected.unwrap_or(p.paths.is_empty() && p.actions.is_empty() && p.from.is_none() && p.to.is_none())
}
/// With `handles`, keys count as selected that have a selected handle only.
pub fn find_keys(s: &Session, p: &Pick, handles: bool) -> Result<Vec<Found>> {
	let only = only_selected(p);
	let mut l = curves(s, p)?;
	let doc = &s.doc;
	l.par_iter_mut().with_min_len(64).for_each(|f| {
		let c = &doc.actions.get(f.action).unwrap().curves[f.curve];
		if c.locked {
			return;
		}
		let e = edit::SAME;
		let (a, b) = (p.from.unwrap_or(f64::NEG_INFINITY) - e, p.to.unwrap_or(f64::INFINITY) + e);
		// keys are sorted: only the ones inside the range are looked at
		let (x, y) = (f.frame(a), f.frame(b));
		let (x, y) = (x.min(y), x.max(y));
		let (i, j) = (c.keys.partition_point(|k| k.frame < x), c.keys.partition_point(|k| k.frame <= y));
		f.keys = (i..j).filter(|i| !only || { let k = &c.keys[*i]; k.selected || handles && (k.selected_left || k.selected_right) }).collect();
	});
	l.retain(|f| !f.keys.is_empty());
	if l.is_empty() {
		bail!("{}", if only { "no keys are selected; select some with anim.select_keys or give paths" } else { "there are no such keys" });
	}
	Ok(l)
}
/// Run over the curves of a filter with write access, on all cores.
pub fn change(s: &mut Session, l: &[Found], f: impl Fn(&Found, &mut FCurve) -> usize + Sync) -> Json {
	let mut by: std::collections::BTreeMap<u32, Vec<Option<&Found>>> = Default::default();
	for x in l {
		let v = by.entry(x.action.idx).or_default();
		v.resize(v.len().max(x.curve + 1), None);
		v[x.curve] = Some(x);
	}
	let ids: Vec<Id<Action>> = by.keys().map(|i| Id::new(*i)).collect();
	let by: Vec<_> = by.into_values().collect();
	let n = std::sync::atomic::AtomicUsize::new(0);
	s.doc.actions.update_many(&ids, |i, a| {
		let k: usize = a.curves.par_iter_mut().zip(by[i].par_iter()).with_min_len(32).filter_map(|(c, x)| x.map(|x| f(x, c))).sum();
		n.fetch_add(k, std::sync::atomic::Ordering::Relaxed);
	});
	json!({ "curves": l.len(), "keys": n.into_inner() })
}
/// Full path of a curve.
pub fn full(doc: &Document, of: DataRef, path: &str) -> String {
	format!("{}/{path}", doc.path_of(of))
}
/// Write the animated values of the present frame into some datablocks, after their keys were changed.
pub fn refresh(doc: &mut Document, of: impl IntoIterator<Item = DataRef>) {
	let frame = doc.active_scene().frame;
	let mut done: Vec<DataRef> = Vec::new();
	for r in of {
		if done.contains(&r) {
			continue;
		}
		done.push(r);
		let Some(a) = doc.anim(r).filter(|a| a.action != Id::NONE || !a.nla.is_empty()).cloned() else { continue };
		let m = nla::Mix::new(doc, r, &a);
		let v = m.eval(frame);
		let l: Vec<(Slot, f64)> = m.paths.iter().zip(v).filter(|x| x.1.is_finite()).map(|(p, v)| (Slot { of: r, path: p.clone() }, v)).collect();
		write(doc, &l);
	}
}
/// The same for the curves that were changed only. Their numbers must still be right.
pub fn refresh_curves(doc: &mut Document, l: &[Found]) {
	let frame = doc.active_scene().frame;
	let plain: FxHashMap<DataRef, bool> = l.iter().map(|f| (f.of, doc.anim(f.of).is_some_and(|a| a.action == f.action && a.nla.is_empty() && a.tweak.is_none()))).collect();
	let v: Vec<(Slot, f64)> = l
		.par_iter()
		.with_min_len(64)
		.filter(|f| plain[&f.of])
		.filter_map(|f| {
			let a = doc.actions.get(f.action)?;
			let c = a.curves.get(f.curve).filter(|c| !c.mute && (!c.keys.is_empty() || c.samples.is_some()))?;
			let v = r3d_anim::curve::eval(c, nla::wrap(a, frame));
			let s = Slot { of: f.of, path: c.path.clone() };
			(v.is_finite() && value_of(doc, &s) != Some(v)).then_some((s, v))
		})
		.collect();
	write(doc, &v);
	refresh(doc, l.iter().map(|f| f.of).filter(|r| !plain[r]));
}
/// Set properties to numbers.
pub fn write(doc: &mut Document, l: &[(Slot, f64)]) {
	for (s, v) in l {
		ensure_pose(doc, std::slice::from_ref(s));
		let p = split(&s.path);
		// leave the datablock alone when nothing changes, so that caches hold
		if value_of(doc, s) == Some(*v) {
			continue;
		}
		if let Some(b) = doc.block_mut(s.of)
			&& let Ok(x) = r3d_core::reflect::walk_mut(b, &p)
		{
			let _ = x.assign(&Value::Float(*v));
		}
	}
}
