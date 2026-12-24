//! Posing bones.
use super::armature::pivot_name;
use super::{armature, need_armature, posed, v3};
use crate::bone_edit::{self as be, FLIP};
use crate::bones::{NONE, Rig};
use crate::constraint::arc;
use crate::keys::{self, Slot, Who};
use crate::{ik, names, skin, solve};
use anyhow::{Result, anyhow, bail};
use glam::{Mat3, Mat4, Quat, Vec3};
use r3d_anim::{curve, edit, nla};
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

params! {
	Pick {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones by name or pattern. Default: the selected ones
		bones: Vec<String>,
	}
	TransformPose {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones by name or pattern. Default: the selected ones
		bones: Vec<String>,
		#[serde(flatten)]
		delta: Delta,
		/// median | individual | cursor | active. Default: the pivot setting of the scene
		pivot: String,
		/// world | local: along each bone's own axes, about its head
		space: String = "world".into(),
		/// Move the bones of the other side too. Default: the X mirror setting of the scene
		mirror: Option<bool>,
		/// Moving a bone bends the chain it hangs on
		auto_ik: bool,
		/// Bones that bend with `auto_ik`; 0 = all connected ones
		chain: usize,
	}
	SetPose {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones by name or pattern. Default: the selected ones
		bones: Vec<String>,
		/// Location
		location: Option<[f32; 3]>,
		/// Rotation as angles about X, Y, Z in degrees
		rotation: Option<[f32; 3]>,
		/// Rotation as a quaternion x, y, z, w
		quaternion: Option<[f32; 4]>,
		/// Scale
		scale: Option<[f32; 3]>,
		/// local: relative to rest | pose: in the space of the armature | world
		space: String = "local".into(),
	}
	Clear {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones by name or pattern. Default: the selected ones
		bones: Vec<String>,
		/// Clear the location
		location: bool = true,
		/// Clear the rotation
		rotation: bool = true,
		/// Clear the scale
		scale: bool = true,
	}
	Paste {
		/// Armature object. Default: the active one
		armature: String,
		/// Only these bones. Default: all that were copied; the selected ones when `selected_only` is set
		bones: Vec<String>,
		/// Only selected bones
		selected_only: bool,
		/// The mirror image: left to right
		flipped: bool,
	}
	ApplyRest {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones that get a new rest position. Default: all
		bones: Vec<String>,
		/// Keep the shape of the skinned meshes too: they are deformed for good
		meshes: bool = true,
	}
	SavePose {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones that belong to the pose. Default: the selected ones, or all when none is selected
		bones: Vec<String>,
		/// Name in the library; an old pose of this name is replaced
		name: String = "Pose".into(),
	}
	ApplyPose {
		/// Armature object. Default: the active one
		armature: String,
		/// Only these bones. Default: all that are in the pose
		bones: Vec<String>,
		/// Pose of the library
		name: String,
		/// How far to go from the present pose to this one
		factor: f64 = 1.0,
		/// The mirror image of the pose
		flipped: bool,
	}
	PoseName {
		/// Pose of the library
		name: String,
	}
	Slide {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones by name or pattern. Default: the selected ones
		bones: Vec<String>,
		/// How far
		factor: f64 = 0.5,
	}
	Propagate {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones by name or pattern. Default: the selected ones
		bones: Vec<String>,
		/// next_key | last_key | every_key | selected_keys | until | markers (makes keys at the selected markers)
		to: String = "next_key".into(),
		/// For `until`: last frame
		frame: f64,
	}
	Modes {
		/// Objects. Default: the selected ones, or the selected bones in pose mode
		objects: Vec<String>,
		/// Bones of the first object
		bones: Vec<String>,
		/// quaternion | xyz | xzy | yxz | yzx | zxy | zyx | axis_angle
		mode: RotationMode,
	}
	AddIk {
		/// Armature object. Default: the active one
		armature: String,
		/// Last bone of the chain. Default: the active one
		bone: String,
		/// Bones in the chain; 0 = all up to the root
		chain: i64 = 2,
		/// Object to reach for. Default: a new control bone
		target: String,
		/// Bone to reach for, of `target` or of this armature
		target_bone: String,
		/// Make a control bone that the knee or elbow points at
		pole: bool,
		/// The last bone turns with the target
		use_rotation: bool,
	}
}
/// Bones by name, else those selected in pose mode.
pub fn picked(s: &Session, o: Id<Object>, rig: &Rig, names: &[String]) -> Result<Vec<usize>> {
	if !names.is_empty() {
		return Ok(keys::pick_names(&rig.names, names)?.iter().map(|n| rig.bone(n).unwrap()).collect());
	}
	let p = &s.doc.objects.get(o).unwrap().pose;
	let l: Vec<usize> = (0..rig.len()).filter(|i| p.get(&rig.names[*i]).is_some_and(|p| p.selected)).collect();
	if l.is_empty() {
		bail!("no bone is selected; name some with `bones`");
	}
	Ok(l)
}
/// The keying set with what has changed.
fn set_name(l: bool, r: bool, s: bool) -> Option<&'static str> {
	Some(match (l, r, s) {
		(false, false, false) => return None,
		(true, false, false) => "location",
		(false, true, false) => "rotation",
		(false, false, true) => "scale",
		(true, true, false) => "loc_rot",
		(true, false, true) => "loc_scale",
		(false, true, true) => "rot_scale",
		_ => "loc_rot_scale",
	})
}
/// Give bones new channels and record them when auto keying is on.
pub fn store(s: &mut Session, o: Id<Object>, list: &[(String, Mat4)]) -> Result<usize> {
	store_as(s, o, list, (false, false, false))
}
/// The same; location, rotation and scale marked with true are recorded even if nothing changes.
fn store_as(s: &mut Session, o: Id<Object>, list: &[(String, Mat4)], (mut l, mut r, mut z): (bool, bool, bool)) -> Result<usize> {
	let x = s.doc.objects.get_mut(o).unwrap();
	for (n, m) in list {
		let p = x.pose.entry(n.clone()).or_default();
		let old = p.clone();
		keys::set_channels(p, *m);
		// what comes back to the same number is not a change
		if p.location.distance(old.location) < 1e-6 {
			p.location = old.location;
		}
		if Mat3::from_mat4(PoseBone { location: Vec3::ZERO, scale: Vec3::ONE, ..p.clone() }.matrix()).abs_diff_eq(Mat3::from_mat4(PoseBone { location: Vec3::ZERO, scale: Vec3::ONE, ..old.clone() }.matrix()), 1e-6) {
			(p.rotation_euler, p.rotation_quaternion, p.rotation_axis_angle) = (old.rotation_euler, old.rotation_quaternion, old.rotation_axis_angle);
		} else {
			r = true;
		}
		if p.scale.distance(old.scale) < 1e-6 {
			p.scale = old.scale;
		}
		l |= p.location != old.location;
		z |= p.scale != old.scale;
	}
	record(s, o, list.iter().map(|x| x.0.clone()).collect(), (l, r, z))
}
fn record(s: &mut Session, object: Id<Object>, bones: Vec<String>, (l, r, z): (bool, bool, bool)) -> Result<usize> {
	match set_name(l, r, z) {
		Some(set) => keys::auto_key(&mut s.doc, set, &[Who { object, bones: Some(bones) }]),
		None => Ok(0),
	}
}

fn transform(s: &mut Session, a: TransformPose) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let l = picked(s, o, &rig, &a.bones)?;
	let (_, w, old) = posed(&s.doc, o);
	let back = w.inverse();
	let connected: Vec<bool> = s.doc.armatures.get(arm).unwrap().bones.iter().enumerate().map(|(i, b)| b.connected && rig.parent[i] != NONE).collect();
	let mut on = vec![false; rig.len()];
	l.iter().for_each(|i| on[*i] = true);
	let local = match a.space.as_str() {
		"world" => false,
		"local" => true,
		x => bail!("space: '{x}' is not one of world, local"),
	};
	let pivot = pivot_name(s, &a.pivot);
	let own = local || pivot == "individual";
	// what hangs on a bone that moves comes along anyway
	let top: Vec<usize> = l.iter().copied().filter(|i| own || !rig.chain(*i, 0).iter().rev().skip(1).any(|p| on[*p as usize])).collect();
	let head = |m: &Mat4| w.transform_point3(m.w_axis.truncate());
	let center = match pivot.as_str() {
		"cursor" => s.doc.active_scene().cursor.location,
		"active" => {
			let n = &s.doc.armatures.get(arm).unwrap().active_bone;
			head(&old[rig.bone(n).ok_or_else(|| anyhow!("there is no active bone to turn about"))?])
		}
		_ => top.iter().map(|i| head(&old[*i])).sum::<Vec3>() / top.len() as f32,
	};
	let x = s.doc.objects.get(o).unwrap();
	let ch = solve::channels(x, &rig);
	// bones as they will be; those below follow
	let mut new = old.clone();
	let mut done = vec![false; rig.len()];
	let mut out: Vec<(usize, Mat4)> = Vec::new();
	let mut act = vec![false; rig.len()];
	top.iter().for_each(|i| act[*i] = true);
	for &i in &rig.order {
		let i = i as usize;
		let p = rig.parent[i];
		if p != NONE && done[p as usize] {
			new[i] = new[p as usize] * old[p as usize].inverse() * old[i];
			done[i] = true;
		}
		if !act[i] {
			continue;
		}
		let h = if own && a.delta.center.is_none() { head(&new[i]) } else { center };
		let mut d = a.delta.clone();
		if local {
			let m = w * new[i];
			d.basis = Some([m.x_axis, m.y_axis, m.z_axis].map(|v| v.truncate().to_array()));
		}
		let mut full = d.matrix(h);
		let tail = w.transform_point3(solve::tail(&rig, &new, i));
		let moved = d.translate.is_some_and(|t| t != [0.0; 3]);
		if moved && a.auto_ik {
			let t = back.transform_point3(full.transform_point3(tail));
			for (k, m) in bend(&rig, &new, i, t, &connected, a.chain) {
				(new[k], done[k]) = (m, true);
				out.push((k, m));
			}
			continue;
		}
		if moved && connected[i] {
			// it cannot leave its parent: it turns towards where its tail should go
			let at = head(&new[i]);
			let line = full.transform_vector3(tail - at);
			let to = line + d.matrix(h).transform_point3(h) - h;
			let side = (w * new[i]).x_axis.truncate();
			let mut turn = full;
			turn.w_axis = glam::Vec4::W;
			full = Mat4::from_translation(at) * Mat4::from_quat(arc(line.normalize_or(Vec3::Y), to.normalize_or(Vec3::Y), side)) * turn * Mat4::from_translation(-at);
		}
		let step = back * full * w;
		// constraints are not part of the channels: the change goes below them
		let m = step * solve::forward(&rig, &new, i, ch[i]);
		new[i] = step * new[i];
		done[i] = true;
		out.push((i, m));
	}
	// channels, seen from the parents where they are now
	let mut list: Vec<(String, Mat4)> = out.iter().map(|(i, m)| (rig.names[*i].clone(), solve::inverse(&rig, &new, *i, *m))).collect();
	if a.mirror.unwrap_or(s.doc.active_scene().tools.mirror_x) {
		let f = Mat4::from_scale(FLIP);
		let more: Vec<_> = list.iter().map(|(n, m)| (names::flip(n), f * *m * f)).filter(|(n, _)| rig.bone(n).is_some() && !list.iter().any(|x| x.0 == *n)).collect();
		list.extend(more);
	}
	let k = store(s, o, &list)?;
	Ok(json!({ "bones": list.len(), "keys": k }))
}
/// Bend the chain above a bone so that its tail gets to a point; new matrices of all its bones.
pub fn bend(rig: &Rig, pose: &[Mat4], i: usize, goal: Vec3, connected: &[bool], count: usize) -> Vec<(usize, Mat4)> {
	let mut chain = vec![i];
	while connected[*chain.last().unwrap()] && (count == 0 || chain.len() < count) {
		chain.push(rig.parent[*chain.last().unwrap()] as usize);
	}
	chain.reverse();
	let mut joints: Vec<Vec3> = chain.iter().map(|k| pose[*k].w_axis.truncate()).collect();
	joints.push(solve::tail(rig, pose, i));
	let len: Vec<f32> = joints.windows(2).map(|w| w[0].distance(w[1])).collect();
	let r = ik::free(&joints, &len, goal, None, pose[chain[0]].x_axis.truncate().normalize_or(Vec3::X), 0.0, 64);
	chain.iter().enumerate().map(|(j, k)| {
		let mut m = Mat4::from_mat3(Mat3::from_quat(r.turns[j]) * Mat3::from_mat4(pose[*k]));
		m.w_axis = r.joints[j].extend(1.0);
		(*k, m)
	}).collect()
}
fn set(s: &mut Session, a: SetPose) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let mut l = picked(s, o, &rig, &a.bones)?;
	l.sort_by_key(|i| rig.depth[*i]);
	let to = match a.space.as_str() {
		"local" => None,
		"pose" => Some(Mat4::IDENTITY),
		"world" => Some(posed(&s.doc, o).1.inverse()),
		x => bail!("space: '{x}' is not one of local, pose, world"),
	};
	let rot = a.rotation.map(|r| Mat3::from_quat(Quat::from_mat3(&euler_mat(v3(r) * std::f32::consts::PI / 180.0, RotationMode::Xyz)))).or(a.quaternion.map(|q| Mat3::from_quat(Some(Quat::from_array(q)).filter(|q| q.length_squared() > 1e-12).unwrap_or_default().normalize())));
	let mut n = 0;
	for i in l {
		let name = rig.names[i].clone();
		let part = |m: Mat4| {
			let (mut sc, mut r, mut t) = decompose(m);
			t = a.location.map_or(t, v3);
			r = rot.unwrap_or(r);
			sc = a.scale.map_or(sc, v3);
			crate::constraint::join(sc, r, t)
		};
		let m = match to {
			None => part(s.doc.objects.get(o).unwrap().pose.get(&name).map_or(Mat4::IDENTITY, PoseBone::matrix)),
			Some(to) => {
				// parents may have been moved by this command
				let p = posed(&s.doc, o).2;
				solve::inverse(&rig, &p, i, to * part(to.inverse() * p[i]))
			}
		};
		store_as(s, o, &[(name, m)], (a.location.is_some(), rot.is_some(), a.scale.is_some()))?;
		n += 1;
	}
	Ok(json!({ "bones": n }))
}
fn clear(s: &mut Session, a: Clear) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let l: Vec<String> = picked(s, o, &rig, &a.bones)?.into_iter().map(|i| rig.names[i].clone()).collect();
	let x = s.doc.objects.get_mut(o).unwrap();
	let z = PoseBone::default();
	for n in &l {
		let Some(p) = x.pose.get_mut(n) else { continue };
		if a.location {
			p.location = z.location;
		}
		if a.rotation {
			(p.rotation_euler, p.rotation_quaternion) = (z.rotation_euler, z.rotation_quaternion);
			p.rotation_axis_angle.w = 0.0;
		}
		if a.scale {
			p.scale = z.scale;
		}
		if a.location && a.rotation && a.scale {
			(p.bbone_curve_in, p.bbone_curve_out, p.bbone_ease_in, p.bbone_ease_out, p.bbone_roll_in, p.bbone_roll_out, p.bbone_scale_in, p.bbone_scale_out) = (z.bbone_curve_in, z.bbone_curve_out, z.bbone_ease_in, z.bbone_ease_out, z.bbone_roll_in, z.bbone_roll_out, z.bbone_scale_in, z.bbone_scale_out);
		}
	}
	let n = l.len();
	let k = record(s, o, l, (a.location, a.rotation, a.scale))?;
	Ok(json!({ "bones": n, "keys": k }))
}

/// Copied poses.
#[derive(Default)]
struct Clip(BTreeMap<String, PoseBone>);
/// Bring a pose onto an armature; `f` goes from the present pose to this one.
fn bring(s: &mut Session, o: Id<Object>, rig: &Rig, pose: &BTreeMap<String, PoseBone>, only: Option<&[usize]>, flipped: bool, f: f64) -> Result<(usize, usize)> {
	let m = Mat4::from_scale(FLIP);
	let mut list = Vec::new();
	let mut props: Vec<(String, PropMap)> = Vec::new();
	for (n, p) in pose {
		let n = if flipped { names::flip(n) } else { n.clone() };
		if rig.bone(&n).is_none_or(|i| only.is_some_and(|l| !l.contains(&i))) {
			continue;
		}
		let new = if flipped { m * p.matrix() * m } else { p.matrix() };
		let old = s.doc.objects.get(o).unwrap().pose.get(&n).map_or(Mat4::IDENTITY, PoseBone::matrix);
		list.push((n.clone(), if f == 1.0 { new } else { r3d_eval::blend(old, new, f as f32) }));
		if !p.props.is_empty() {
			props.push((n, p.props.clone()));
		}
	}
	if list.is_empty() {
		bail!("no bone of this pose is in the armature{}", if only.is_some() { " and chosen" } else { "" });
	}
	for (n, l) in props {
		let p = s.doc.objects.get_mut(o).unwrap().pose.entry(n).or_default();
		for (k, v) in l {
			let old = p.props.get(&k).cloned().unwrap_or(v.clone());
			p.props.insert(k, old.lerp(&v, f));
		}
	}
	let k = store(s, o, &list)?;
	Ok((list.len(), k))
}
fn paste(s: &mut Session, a: Paste) -> Result<Json> {
	let c = s.ext_opt::<Clip>().map(|c| c.0.clone()).filter(|c| !c.is_empty()).ok_or_else(|| anyhow!("no pose was copied yet"))?;
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let only = if a.bones.is_empty() && !a.selected_only { None } else { Some(picked(s, o, &rig, &a.bones)?) };
	let (n, k) = bring(s, o, &rig, &c, only.as_deref(), a.flipped, 1.0)?;
	Ok(json!({ "bones": n, "keys": k }))
}

fn apply_rest(s: &mut Session, a: ApplyRest) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let l = if a.bones.is_empty() { (0..rig.len()).collect() } else { picked(s, o, &rig, &a.bones)? };
	let (world, _, pose) = posed(&s.doc, o);
	let mut on = vec![false; rig.len()];
	l.iter().for_each(|i| on[*i] = true);
	// what hangs on these bones moves along at rest, and so keeps its own pose
	let mut moves = vec![Mat4::IDENTITY; rig.len()];
	for &i in &rig.order {
		let (i, p) = (i as usize, rig.parent[i as usize]);
		if on[i] {
			moves[i] = pose[i] * rig.inv[i];
		} else if p != NONE {
			moves[i] = moves[p as usize];
		}
	}
	let mut meshes = 0;
	if a.meshes {
		let mut done: Vec<Id<Mesh>> = Vec::new();
		for id in s.doc.objects.ids() {
			let x = s.doc.objects.get(id).unwrap();
			let Some(m) = x.data_id::<Mesh>().filter(|m| !done.contains(m)) else { continue };
			let Some(k) = x.modifiers.iter().find(|k| k.kind == "armature" && k.params.get("object").and_then(Value::as_ref) == Some(o.into())) else { continue };
			let f = skin::Mover::new(&s.doc, &world, id, k, Some((&on, &moves)))?;
			let me = s.doc.meshes.get_mut(m).unwrap();
			for key in &mut me.shape_keys {
				key.positions = f.go(&key.positions).into();
			}
			me.positions = f.go(&me.positions).into();
			done.push(m);
			meshes += 1;
		}
	}
	let x = s.doc.armatures.get_mut(arm).unwrap();
	for i in 0..rig.len() {
		let b = &mut x.bones[i];
		if !on[i] {
			if moves[i] != Mat4::IDENTITY {
				be::transform(b, moves[i]);
			}
			continue;
		}
		let m = pose[i];
		(b.head, b.tail) = (m.w_axis.truncate(), solve::tail(&rig, &pose, i));
		b.roll = be::roll_to(b.head, b.tail, m.z_axis.truncate()).unwrap_or(b.roll);
	}
	be::settle(x);
	// the others look the same as before
	let new = super::rig(s, arm)?;
	let mut now = pose.clone();
	l.iter().for_each(|i| now[*i] = new.rest[*i]);
	let mut list = Vec::new();
	for &i in &new.order {
		let i = i as usize;
		if on[i] {
			list.push((new.names[i].clone(), Mat4::IDENTITY));
		} else {
			list.push((new.names[i].clone(), solve::inverse(&new, &now, i, now[i])));
		}
	}
	let x = s.doc.objects.get_mut(o).unwrap();
	for (n, m) in list {
		if let Some(p) = x.pose.get_mut(&n) {
			keys::set_channels(p, m);
		} else if !m.abs_diff_eq(Mat4::IDENTITY, 1e-6) {
			keys::set_channels(x.pose.entry(n).or_default(), m);
		}
	}
	Ok(json!({ "bones": l.len(), "meshes": meshes }))
}

const MARK: &str = "pose";
const LIBRARY: &str = "pose_library";
fn library(s: &Session, name: &str) -> Result<Id<Action>> {
	s.doc.actions.find(name).filter(|a| s.doc.actions.get(*a).unwrap().props.contains_key(MARK)).ok_or_else(|| {
		let all: Vec<&str> = s.doc.actions.iter().filter(|a| a.1.props.contains_key(MARK)).map(|a| a.1.name.as_str()).collect();
		anyhow!("no pose '{name}' in the library; {}", if all.is_empty() { "it is empty".into() } else { format!("there are {}", all.join(", ")) })
	})
}
fn save_pose(s: &mut Session, a: SavePose) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let l = match picked(s, o, &rig, &a.bones) {
		Err(_) if a.bones.is_empty() => (0..rig.len()).collect(),
		r => r?,
	};
	let x = s.doc.objects.get(o).unwrap();
	let z = PoseBone::default();
	let mut act = Action { name: a.name.clone(), ..Default::default() };
	act.props.insert(MARK.into(), true.into());
	for &i in &l {
		let n = &rig.names[i];
		let p = x.pose.get(n).unwrap_or(&z);
		let q = Quat::from_mat3(&decompose(p.matrix()).1);
		let head = format!("pose/{}", reflect::seg(n));
		let mut add = |path: String, v: f64| {
			let mut c = FCurve { path, group: n.clone(), ..Default::default() };
			edit::insert(&mut c, 1.0, v, Some(Interp::Constant));
			act.curves.push(c);
		};
		(0..3).for_each(|k| add(format!("{head}/location/{k}"), p.location[k] as f64));
		(0..4).for_each(|k| add(format!("{head}/rotation_quaternion/{k}"), q.to_array()[k] as f64));
		(0..3).for_each(|k| add(format!("{head}/scale/{k}"), p.scale[k] as f64));
		p.props.iter().filter_map(|(k, v)| Some((k, v.as_f64()?))).for_each(|(k, v)| add(format!("{head}/props/{}", reflect::seg(k)), v));
	}
	let id = match library(s, &a.name) {
		Ok(i) => {
			*s.doc.actions.get_mut(i).unwrap() = act;
			i
		}
		_ => s.doc.actions.add(act),
	};
	// the armature uses its poses, so that cleaning up does not take them away
	let me = Value::Ref(id.into());
	if let Value::List(l) = s.doc.armatures.get_mut(arm).unwrap().props.entry(LIBRARY.into()).or_insert(Value::List(Vec::new()))
		&& !l.contains(&me)
	{
		l.push(me);
	}
	Ok(json!({ "pose": s.doc.actions.get(id).unwrap().name, "bones": l.len() }))
}
fn read_pose(a: &Action) -> BTreeMap<String, PoseBone> {
	let mut out: BTreeMap<String, PoseBone> = BTreeMap::new();
	for c in &a.curves {
		let p = reflect::split(&c.path);
		if p.len() < 4 || p[0] != "pose" {
			continue;
		}
		let b = out.entry(p[1].clone()).or_default();
		let v = Value::Float(curve::eval(c, 1.0));
		if p[2] == "props" {
			b.props.insert(p[3].clone(), v);
		} else if let Ok(f) = reflect::walk_mut(b, &p[2..]) {
			let _ = f.assign(&v);
		}
	}
	out
}
fn apply_pose(s: &mut Session, a: ApplyPose) -> Result<Json> {
	let id = library(s, &a.name)?;
	let p = read_pose(s.doc.actions.get(id).unwrap());
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let only = if a.bones.is_empty() { None } else { Some(picked(s, o, &rig, &a.bones)?) };
	let (n, k) = bring(s, o, &rig, &p, only.as_deref(), a.flipped, a.factor)?;
	Ok(json!({ "bones": n, "keys": k }))
}

/// Mix the present pose with the keys before and after the present frame, or with rest.
fn slide(s: &mut Session, a: Slide, op: &str) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let l: Vec<String> = picked(s, o, &rig, &a.bones)?.into_iter().map(|i| rig.names[i].clone()).collect();
	let of = DataRef::from(o);
	let anim = s.doc.anim(of).unwrap().clone();
	let frame = nla::action_frame(&anim, s.doc.active_scene().frame);
	let empty = Action::default();
	let act = s.doc.actions.get(anim.action).unwrap_or(&empty);
	let x = s.doc.objects.get(o).unwrap();
	let mut out: Vec<(Slot, f64)> = Vec::new();
	let mut hit = [false; 3];
	for n in &l {
		let p = x.pose.get(n).cloned().unwrap_or_default();
		for (g, (field, count)) in [("location", 3), (keys::rotation_name(p.rotation_mode), if keys::rotation_name(p.rotation_mode) == "rotation_euler" { 3 } else { 4 }), ("scale", 3)].into_iter().enumerate() {
			let slots: Vec<Slot> = (0..count).map(|k| Slot { of, path: format!("pose/{}/{field}/{k}", reflect::seg(n)) }).collect();
			let cs: Vec<Option<&FCurve>> = slots.iter().map(|s| act.curves.iter().find(|c| c.path == s.path && !c.keys.is_empty())).collect();
			let now: Vec<f64> = slots.iter().map(|x| keys::value_of(&s.doc, x).or_else(|| nla::default_value(of, &reflect::split(&x.path))).unwrap_or(0.0)).collect();
			let rest: Vec<f64> = slots.iter().map(|x| nla::default_value(of, &reflect::split(&x.path)).unwrap_or(0.0)).collect();
			let have = cs.iter().any(Option::is_some);
			if op != "rest" && !have {
				continue;
			}
			// the whole vector is taken at one time
			let all = || cs.iter().flatten().flat_map(|c| &c.keys).map(|k| k.frame);
			let before = all().filter(|f| *f < frame - edit::SAME).fold(f64::MIN, f64::max);
			let after = all().filter(|f| *f > frame + edit::SAME).fold(f64::MAX, f64::min);
			let (t0, t1) = match (before > f64::MIN, after < f64::MAX) {
				(true, true) => (before, after),
				(true, false) => (before, before),
				(false, true) => (after, after),
				_ if op == "rest" => (frame, frame),
				_ => continue,
			};
			let at = |t: f64| -> Vec<f64> { cs.iter().zip(&now).map(|(c, v)| c.map_or(*v, |c| curve::eval(c, t))).collect() };
			let (p, mut q) = (at(t0), at(t1));
			let quat = field == "rotation_quaternion";
			if quat && p.iter().zip(&q).map(|(a, b)| a * b).sum::<f64>() < 0.0 {
				q.iter_mut().for_each(|v| *v = -*v);
			}
			let mix = |a: &[f64], b: &[f64], f: f64| -> Vec<f64> { a.iter().zip(b).map(|(a, b)| a + (b - a) * f).collect() };
			let u = if t1 > t0 { (frame - t0) / (t1 - t0) } else { 0.0 };
			let line = mix(&p, &q, u);
			let mut v = match op {
				"breakdown" => mix(&p, &q, a.factor),
				"push" => mix(&line, &now, 1.0 + a.factor),
				"relax" => mix(&now, &line, a.factor),
				"rest" => mix(&now, &rest, a.factor),
				_ => mix(&now, if a.factor < 0.0 { &p } else { &q }, a.factor.abs()),
			};
			if quat {
				let k = v.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-9);
				v.iter_mut().for_each(|x| *x /= k);
			}
			hit[g] = true;
			out.extend(slots.into_iter().zip(v));
		}
	}
	if out.is_empty() {
		bail!("these bones have no keys to go by");
	}
	keys::write(&mut s.doc, &out);
	let k = record(s, o, l, (hit[0], hit[1], hit[2]))?;
	Ok(json!({ "channels": out.len(), "keys": k }))
}
fn propagate(s: &mut Session, a: Propagate) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let bones: Vec<String> = picked(s, o, &rig, &a.bones)?.into_iter().map(|i| rig.names[i].clone()).collect();
	let of = DataRef::from(o);
	let anim = s.doc.anim(of).unwrap().clone();
	let frame = nla::action_frame(&anim, s.doc.active_scene().frame);
	let marks: Vec<f64> = s.doc.active_scene().markers.iter().filter(|m| m.selected).map(|m| m.frame).collect();
	let Some(act) = s.doc.actions.get(anim.action) else { bail!("the armature has no keys yet") };
	let heads: Vec<String> = bones.iter().map(|b| format!("pose/{}/", reflect::seg(b))).collect();
	let l: Vec<(usize, f64)> = act.curves.iter().enumerate().filter(|c| !c.1.locked && c.1.samples.is_none() && heads.iter().any(|h| c.1.path.starts_with(h))).filter_map(|(i, c)| Some((i, keys::value_of(&s.doc, &Slot { of, path: c.path.clone() })?))).collect();
	let act = s.doc.actions.get_mut(anim.action).unwrap();
	let mut n = 0;
	for (i, v) in l {
		let c = &mut act.curves[i];
		let shift = |c: &mut FCurve, k: usize, v: f64| {
			let d = v - c.keys[k].value;
			let k = &mut c.keys[k];
			(k.value, k.left_y, k.right_y) = (v, k.left_y + d, k.right_y + d);
		};
		let later: Vec<usize> = (0..c.keys.len()).filter(|k| c.keys[*k].frame > frame + edit::SAME).collect();
		let picks: Vec<usize> = match a.to.as_str() {
			"next_key" => later.first().copied().into_iter().collect(),
			"last_key" => later.last().copied().into_iter().collect(),
			"every_key" => later,
			"selected_keys" => later.into_iter().filter(|k| c.keys[*k].selected).collect(),
			"until" => later.into_iter().filter(|k| c.keys[*k].frame <= a.frame + edit::SAME).collect(),
			"markers" => {
				for m in &marks {
					edit::insert(c, *m, v, None);
					n += 1;
				}
				continue;
			}
			t => bail!("to: '{t}' is not one of next_key, last_key, every_key, selected_keys, until, markers"),
		};
		for k in picks {
			shift(c, k, v);
			n += 1;
		}
		curve::update_handles(c);
	}
	if n == 0 {
		bail!("{}", if a.to == "markers" { "no marker is selected" } else { "there are no keys after the present frame to pass the pose on to" });
	}
	Ok(json!({ "keys": n }))
}

/// Change how rotations are written, in the pose and in the keys.
fn rotation_mode(s: &mut Session, a: Modes) -> Result<Json> {
	let who = keys::who(s, &a.objects, &a.bones)?;
	let mut n = 0;
	for w in who {
		let of = DataRef::from(w.object);
		let list: Vec<Option<String>> = match w.bones {
			Some(b) => b.into_iter().map(Some).collect(),
			None => vec![None],
		};
		for b in list {
			let x = s.doc.objects.get_mut(w.object).unwrap();
			let head = b.as_ref().map(|b| format!("pose/{}/", reflect::seg(b))).unwrap_or_default();
			let as_bone = |o: &Object| PoseBone { rotation_mode: o.rotation_mode, rotation_euler: o.rotation_euler, rotation_quaternion: o.rotation_quaternion, rotation_axis_angle: o.rotation_axis_angle, ..Default::default() };
			let old = match &b {
				Some(b) => x.pose.entry(b.clone()).or_default().clone(),
				None => as_bone(x),
			};
			if old.rotation_mode == a.mode {
				continue;
			}
			let turn = |p: &PoseBone| Mat4::from_mat3(Mat3::from_mat4(PoseBone { location: Vec3::ZERO, scale: Vec3::ONE, ..p.clone() }.matrix()));
			let mut p = PoseBone { rotation_mode: a.mode, rotation_euler: Vec3::ZERO, ..old.clone() };
			p.rotation_quaternion = Quat::IDENTITY;
			let (l, sc) = (p.location, p.scale);
			keys::set_channels(&mut p, turn(&old));
			(p.location, p.scale) = (l, sc);
			match &b {
				Some(b) => {
					x.pose.insert(b.clone(), p);
				}
				None => (x.rotation_mode, x.rotation_euler, x.rotation_quaternion, x.rotation_axis_angle) = (a.mode, p.rotation_euler, p.rotation_quaternion, p.rotation_axis_angle),
			}
			n += 1;
			let act = x.anim.action;
			let (from, to) = (format!("{head}{}", keys::rotation_name(old.rotation_mode)), format!("{head}{}", keys::rotation_name(a.mode)));
			let Some(act) = s.doc.actions.get(act).is_some_and(|c| c.curves.iter().any(|c| c.path.starts_with(&from))).then(|| s.doc.actions.get_mut(act).unwrap()) else { continue };
			let cs: Vec<FCurve> = act.curves.iter().filter(|c| c.path.rsplit_once('/').is_some_and(|p| p.0 == from)).cloned().collect();
			let mut frames: Vec<&Keyframe> = cs.iter().flat_map(|c| &c.keys).collect();
			frames.sort_by(|a, b| a.frame.total_cmp(&b.frame));
			frames.dedup_by(|a, b| (a.frame - b.frame).abs() < edit::SAME);
			let count = if to.ends_with("euler") { 3 } else { 4 };
			let mut new: Vec<FCurve> = (0..count).map(|k| FCurve { path: format!("{to}/{k}"), group: cs[0].group.clone(), extrapolation: cs[0].extrapolation, ..Default::default() }).collect();
			let mut last = PoseBone { rotation_mode: a.mode, ..Default::default() };
			for k in &frames {
				let mut q = old.clone();
				for c in &cs {
					let i: usize = c.path.rsplit('/').next().and_then(|i| i.parse().ok()).unwrap_or(0);
					let v = curve::eval(c, k.frame) as f32;
					match old.rotation_mode {
						RotationMode::Quaternion => {
							let mut a = q.rotation_quaternion.to_array();
							a[i] = v;
							q.rotation_quaternion = Quat::from_array(a);
						}
						RotationMode::AxisAngle => q.rotation_axis_angle[i] = v,
						_ => q.rotation_euler[i] = v,
					}
				}
				let was = last.rotation_quaternion;
				keys::set_channels(&mut last, turn(&q));
				if last.rotation_quaternion.dot(was) < 0.0 {
					last.rotation_quaternion = -last.rotation_quaternion;
				}
				let v: Vec<f32> = match a.mode {
					RotationMode::Quaternion => last.rotation_quaternion.to_array().to_vec(),
					RotationMode::AxisAngle => last.rotation_axis_angle.to_array().to_vec(),
					_ => last.rotation_euler.to_array().to_vec(),
				};
				for (c, v) in new.iter_mut().zip(v) {
					let i = edit::insert(c, k.frame, v as f64, Some(k.interp));
					(c.keys[i].easing, c.keys[i].kind, c.keys[i].selected) = (k.easing, k.kind, k.selected);
				}
			}
			act.curves.retain(|c| c.path.rsplit_once('/').is_none_or(|p| p.0 != from && p.0 != to));
			act.curves.extend(new);
			keys::refresh(&mut s.doc, [of]);
		}
	}
	Ok(json!({ "changed": n }))
}

/// Constraint with the defaults of its kind.
pub fn constraint(doc: &Document, kind: &str, target: Id<Object>, sub: &str, params: &[(&str, Value)]) -> Constraint {
	let d = defs::def(DefKind::Constraint, kind).unwrap_or_else(|| panic!("no constraint {kind}"));
	let mut p = commands::fill_params(doc, &d, &Default::default()).unwrap_or_default();
	p.extend(params.iter().map(|(k, v)| (k.to_string(), v.clone())));
	Constraint { name: d.label.clone(), kind: kind.into(), target, subtarget: sub.into(), params: p, ..Default::default() }
}
pub fn put_constraint(doc: &mut Document, o: Id<Object>, bone: &str, mut c: Constraint) -> String {
	let x = doc.objects.get_mut(o).unwrap();
	let l = if bone.is_empty() { &mut x.constraints } else { &mut x.pose.entry(bone.into()).or_default().constraints };
	c.name = names::unique(&c.name, |n| l.iter().any(|c| c.name == n));
	let n = c.name.clone();
	l.push(c);
	n
}
fn add_ik(s: &mut Session, a: AddIk) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let x = s.doc.armatures.get(arm).unwrap();
	let bone = if a.bone.is_empty() { x.active_bone.clone() } else { a.bone.clone() };
	let i = x.bone_index(&bone).ok_or_else(|| anyhow!("{}", if bone.is_empty() { "name the last bone of the chain".into() } else { format!("no bone '{bone}'") }))?;
	let rig = super::rig(s, arm)?;
	let chain = rig.chain(i, a.chain.max(0) as usize);
	let b = x.bones[i].clone();
	let stem = |what: &str| {
		let side = names::side_of(&bone);
		let base = match side {
			0 => bone.clone(),
			_ => bone.trim_end_matches(".L").trim_end_matches(".R").to_string(),
		};
		names::with_side(&format!("{base}_{what}"), if base == bone { 0 } else { side })
	};
	let mut made = Vec::new();
	let (target, sub) = if !a.target.is_empty() || !a.target_bone.is_empty() {
		let t = if a.target.is_empty() { o } else { s.object(&a.target)? };
		if !a.target_bone.is_empty() && !keys::bone_names(&s.doc, t).contains(&a.target_bone) {
			bail!("no bone '{}' to reach for", a.target_bone);
		}
		if t == o && rig.bone(&a.target_bone).is_some_and(|t| chain.contains(&(t as u32))) {
			bail!("a chain cannot reach for one of its own bones");
		}
		(t, a.target_bone.clone())
	} else {
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let name = be::free_name(x, &stem("ik"));
		let d = (b.tail - b.head).normalize_or(Vec3::Y) * b.length() * 0.5;
		x.bones.push(Bone { name: name.clone(), head: b.tail, tail: b.tail + d, roll: b.roll, deform: false, ..Default::default() });
		made.push(name.clone());
		(o, name)
	};
	let mut p: Vec<(&str, Value)> = vec![("chain_count", a.chain.into()), ("use_rotation", a.use_rotation.into())];
	if a.pole {
		if chain.len() < 2 {
			bail!("a chain of one bone has no joint that could point at a pole");
		}
		let (h, t) = (rig.rest[chain[0] as usize].w_axis.truncate(), b.tail);
		let mid = rig.rest[chain[chain.len() / 2] as usize].w_axis.truncate();
		let dir = (t - h).normalize_or(Vec3::Y);
		let off = mid - h - dir * dir.dot(mid - h);
		let len = h.distance(t).max(b.length());
		// a straight chain bends where its first bone's Z axis points away from
		let out = if off.length() > 1e-4 * len { off.normalize() } else { -rig.rest[chain[0] as usize].z_axis.truncate() };
		let at = mid + out * len * 0.75;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let name = be::free_name(x, &stem("pole"));
		x.bones.push(Bone { name: name.clone(), head: at, tail: at + out * len * 0.15, deform: false, ..Default::default() });
		made.push(name.clone());
		p.extend([("pole_target", Value::Ref(o.into())), ("pole_subtarget", name.as_str().into())]);
	}
	let c = constraint(&s.doc, "ik", target, &sub, &p);
	let name = put_constraint(&mut s.doc, o, &bone, c);
	Ok(json!({ "constraint": name, "bone": bone, "controls": made }))
}

pub fn register(r: &mut Registry) {
	r.add::<TransformPose, _, _>("pose.transform", "Transform Pose", "Move, turn and scale the selected bones in pose mode. A bone that sits on its parent's tail turns instead of moving.", transform).menu("Pose/Transform").poll(need_armature);
	r.add::<SetPose, _, _>("pose.set", "Set Pose", "Put bones to an exact location, rotation and scale: relative to rest, in the armature, or in the world.", set).menu("Pose/Transform").poll(need_armature);
	r.add::<Clear, _, _>("pose.clear", "Clear Transform", "Back to the rest position.", clear).menu("Pose/Clear").poll(need_armature);
	r.add::<Pick, _, _>("pose.clear_location", "Clear Location", "Back to the place at rest.", |s, a| clear(s, Clear { armature: a.armature, bones: a.bones, rotation: false, scale: false, ..Default::default() })).keys(&["pose:Alt+G"]).menu("Pose/Clear").poll(need_armature);
	r.add::<Pick, _, _>("pose.clear_rotation", "Clear Rotation", "Back to the rotation at rest.", |s, a| clear(s, Clear { armature: a.armature, bones: a.bones, location: false, scale: false, ..Default::default() })).keys(&["pose:Alt+R"]).menu("Pose/Clear").poll(need_armature);
	r.add::<Pick, _, _>("pose.clear_scale", "Clear Scale", "Back to the size at rest.", |s, a| clear(s, Clear { armature: a.armature, bones: a.bones, location: false, rotation: false, ..Default::default() })).keys(&["pose:Alt+S"]).menu("Pose/Clear").poll(need_armature);
	r.add::<Pick, _, _>("pose.copy", "Copy Pose", "Remember the pose of bones.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let rig = super::rig(s, arm)?;
		let l = picked(s, o, &rig, &a.bones)?;
		let x = s.doc.objects.get(o).unwrap();
		let c = Clip(l.iter().map(|i| (rig.names[*i].clone(), x.pose.get(&rig.names[*i]).cloned().unwrap_or_default())).collect());
		s.set_ext(c);
		Ok(json!({ "bones": l.len() }))
	})
	.no_undo()
	.keys(&["pose:Ctrl+C"])
	.menu("Pose")
	.poll(need_armature);
	r.add::<Paste, _, _>("pose.paste", "Paste Pose", "Give bones the pose that was copied, to the bones of the same names.", paste).keys(&["pose:Ctrl+V"]).menu("Pose").poll(need_armature);
	r.add::<Paste, _, _>("pose.paste_flipped", "Paste Pose Flipped", "Give the other side the mirror image of the pose that was copied.", |s, a| paste(s, Paste { flipped: true, ..a })).keys(&["pose:Ctrl+Shift+V"]).menu("Pose").poll(need_armature);
	r.add::<Pick, _, _>("pose.flip", "Mirror Pose", "The mirror image of the pose: left and right change places. With no bone selected: the whole pose.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let rig = super::rig(s, arm)?;
		let l = match picked(s, o, &rig, &a.bones) {
			Err(_) if a.bones.is_empty() => (0..rig.len()).collect(),
			r => r?,
		};
		let x = s.doc.objects.get(o).unwrap();
		let mut p: BTreeMap<String, PoseBone> = BTreeMap::new();
		for i in l {
			for n in [rig.names[i].clone(), names::flip(&rig.names[i])] {
				p.insert(n.clone(), x.pose.get(&n).cloned().unwrap_or_default());
			}
		}
		let (n, k) = bring(s, o, &rig, &p, None, true, 1.0)?;
		Ok(json!({ "bones": n, "keys": k }))
	})
	.menu("Pose")
	.poll(need_armature);
	r.add::<ApplyRest, _, _>("pose.apply_rest", "Apply Pose as Rest Pose", "Make the present pose the rest position. Skinned meshes keep their present shape for good.", apply_rest).keys(&["pose:Ctrl+A"]).menu("Pose/Apply").poll(need_armature);
	r.add::<Pick, _, _>("pose.apply_visual", "Apply Visual Transform", "Write what constraints and IK do into the bones' own channels.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let rig = super::rig(s, arm)?;
		let l = picked(s, o, &rig, &a.bones)?;
		let p = posed(&s.doc, o).2;
		let list: Vec<(String, Mat4)> = l.iter().map(|i| (rig.names[*i].clone(), solve::inverse(&rig, &p, *i, p[*i]))).collect();
		let k = store(s, o, &list)?;
		Ok(json!({ "bones": list.len(), "keys": k }))
	})
	.menu("Pose/Apply")
	.poll(need_armature);
	r.add::<SavePose, _, _>("pose.save", "Save to Pose Library", "Keep the pose of bones under a name.", save_pose).menu("Pose/Library").poll(need_armature);
	r.add::<ApplyPose, _, _>("pose.apply", "Apply Library Pose", "Go to a pose of the library, all the way or part of it.", apply_pose).menu("Pose/Library").drag(Drag::Factor("factor")).poll(need_armature);
	r.add::<PoseName, _, _>("pose.delete", "Delete Library Pose", "Take a pose out of the library.", |s, a| {
		let id = library(s, &a.name)?;
		let me = Value::Ref(id.into());
		for i in s.doc.armatures.ids() {
			if matches!(s.doc.armatures.get(i).unwrap().props.get(LIBRARY), Some(Value::List(l)) if l.contains(&me))
				&& let Some(Value::List(l)) = s.doc.armatures.get_mut(i).unwrap().props.get_mut(LIBRARY)
			{
				l.retain(|v| *v != me);
			}
		}
		s.doc.remove_ref(id.into());
		Ok(())
	})
	.menu("Pose/Library");
	r.add::<NoParams, _, _>("pose.list", "List Library Poses", "The poses of the library with their bones.", |s, _| {
		let l: Vec<Json> = s.doc.actions.iter().filter(|a| a.1.props.contains_key(MARK)).map(|(_, a)| json!({ "name": a.name, "bones": read_pose(a).keys().collect::<Vec<_>>() })).collect();
		Ok(json!(l))
	})
	.no_undo();
	r.add::<Slide, _, _>("pose.breakdown", "Breakdown", "A pose between the keys before (0) and after (1).", |s, a| slide(s, a, "breakdown")).keys(&["pose:Shift+E"]).menu("Pose/In-Betweens").drag(Drag::Factor("factor")).poll(need_armature);
	r.add::<Slide, _, _>("pose.push", "Push from Breakdown", "Make the pose stronger: away from the line between its neighbours.", |s, a| slide(s, a, "push")).keys(&["pose:Ctrl+E"]).menu("Pose/In-Betweens").drag(Drag::Factor("factor")).poll(need_armature);
	r.add::<Slide, _, _>("pose.relax", "Relax to Breakdown", "Make the pose weaker: towards the line between its neighbours.", |s, a| slide(s, a, "relax")).keys(&["pose:Alt+E"]).menu("Pose/In-Betweens").drag(Drag::Factor("factor")).poll(need_armature);
	r.add::<Slide, _, _>("pose.blend_to_neighbor", "Blend to Neighbour", "Towards the key before (-1) or after (1).", |s, a| slide(s, a, "neighbor")).keys(&["pose:Shift+Alt+E"]).menu("Pose/In-Betweens").drag(Drag::Factor("factor")).poll(need_armature);
	r.add::<Slide, _, _>("pose.blend_to_rest", "Relax to Rest Pose", "Towards the rest position.", |s, a| slide(s, a, "rest")).menu("Pose/In-Betweens").drag(Drag::Factor("factor")).poll(need_armature);
	r.add::<Propagate, _, _>("pose.propagate", "Propagate Pose", "Pass the present pose on to later keys.", propagate).keys(&["pose:Alt+P"]).menu("Pose").poll(need_armature);
	r.add::<Modes, _, _>("pose.set_rotation_mode", "Set Rotation Mode", "Change how the rotation of bones or objects is written. The pose and the keys are converted.", rotation_mode).keys(&["pose:Ctrl+R"]).menu("Pose");
	r.add::<AddIk, _, _>("pose.add_ik", "Add IK", "Let a chain of bones reach for a target. Without a target, a control bone is made, and on request one for the knee or elbow.", add_ik).keys(&["pose:Shift+I"]).menu("Pose/Inverse Kinematics").poll(need_armature);
	r.add::<Pick, _, _>("pose.remove_ik", "Remove IK", "Take IK constraints off bones. The pose they gave stays.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let rig = super::rig(s, arm)?;
		let l = picked(s, o, &rig, &a.bones)?;
		let p = posed(&s.doc, o).2;
		let x = s.doc.objects.get(o).unwrap();
		let mut touched: BTreeSet<usize> = BTreeSet::new();
		let mut n = 0;
		for &i in &l {
			for c in x.pose.get(&rig.names[i]).into_iter().flat_map(|p| &p.constraints).filter(|c| matches!(c.kind.as_str(), "ik" | "spline_ik")) {
				n += 1;
				let count = c.params.get("chain_count").and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
				touched.extend(rig.chain(i, count).iter().map(|k| *k as usize));
			}
		}
		if n == 0 {
			bail!("these bones have no IK");
		}
		let x = s.doc.objects.get_mut(o).unwrap();
		for &i in &l {
			if let Some(p) = x.pose.get_mut(&rig.names[i]) {
				p.constraints.retain(|c| !matches!(c.kind.as_str(), "ik" | "spline_ik"));
			}
		}
		let list: Vec<(String, Mat4)> = touched.iter().map(|i| (rig.names[*i].clone(), solve::inverse(&rig, &p, *i, p[*i]))).collect();
		store(s, o, &list)?;
		Ok(json!({ "constraints": n }))
	})
	.keys(&["pose:Ctrl+Alt+I"])
	.menu("Pose/Inverse Kinematics")
	.poll(need_armature);
}
