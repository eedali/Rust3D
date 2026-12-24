//! Motion from one rig to another, and between the controls of one rig: which bone is which part of a body, following
//! the turns of another figure, switching limbs between FK and IK without a jump.
use super::{armature, at_frame, need_armature};
use crate::bones::{NONE, Rig};
use crate::keys::{self, How, Slot};
use crate::{names, solve};
use anyhow::{Result, anyhow, bail};
use glam::{Mat3, Mat4, Quat, Vec3};
use r3d_anim::{Plan, edit};
use r3d_core::*;
use r3d_eval::World;
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

params! {
	GuessMap {
		/// Armature object that has the motion
		source: String,
		/// Armature object that gets it. Default: the active one
		target: String,
	}
	Retarget {
		/// Armature object that has the motion
		source: String,
		/// Armature object that gets it. Default: the active one
		target: String,
		/// Action of the source. Default: whatever moves it now
		action: String,
		/// Name of the new action. Default: made of the action and the target
		name: String,
		/// Bones of the target and the bones of the source they follow, on top of what the names tell; empty = this bone stays out
		map: BTreeMap<String, String>,
		/// Find out by the names which bones belong together
		guess: bool = true,
		/// First frame. Default: that of the action
		from: Option<f64>,
		/// Last frame
		to: Option<f64>,
		/// Frames between keys
		step: f64 = 1.0,
		/// Where the way through the scene goes: hips | root (the bone above the hips) | none (it stays in place)
		root_motion: String = "hips".into(),
		/// Factor of the way. Default: by the length of the legs
		scale: Option<f32>,
		/// Even out arms and legs that point elsewhere at rest: T pose against A pose
		match_rest: bool = true,
		/// Also key the IK controls and leave the limbs on IK
		ik: bool,
		/// Above 0: thin out the keys as long as they stay this close (metres, radians)
		tolerance: f64,
	}
	Snap {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones or controls of the limbs. Default: the selected ones, or all limbs with IK
		bones: Vec<String>,
		/// ik | fk
		to: String = "ik".into(),
		/// Do it for every frame from here, with keys. Default: only the present frame
		from: Option<f64>,
		/// to here
		until: Option<f64>,
	}
}

// ---- what a bone is

type Part = (&'static str, i32, u32);
/// Parts of a body by the names of the bones, in the styles of the usual programs.
fn part(name: &str) -> Option<(&'static str, u32)> {
	let k = names::plain(name);
	let low = name.to_ascii_lowercase();
	if low.starts_with("mch") || low.starts_with("org-") {
		return None;
	}
	let mut k = k.as_str();
	for p in ["mixamorig", "valvebiped", "bip001", "bip01", "bip1", "jbipc", "jbip", "def"] {
		k = k.strip_prefix(p).map_or(k, |r| r.trim_start_matches(|c: char| c.is_ascii_digit()));
	}
	if ["twist", "ctrl", "control", "target", "pole", "helper", "roll", "corrective", "metacarpal", "nub", "endsite"].iter().any(|w| k.contains(w)) || k.starts_with("ik") || k.ends_with("end") || k.ends_with("tip") {
		return None;
	}
	let stem = k.trim_end_matches(|c: char| c.is_ascii_digit());
	let n: u32 = k[stem.len()..].parse().unwrap_or(0);
	let has = |l: &[&str]| l.iter().any(|w| stem.contains(w));
	let spine = has(&["spine", "chest", "torso", "waist", "abdomen", "stomach", "belly"]) || stem == "back" || stem == "lowerback";
	if spine {
		return Some(("spine", n));
	}
	let joint = if has(&["proximal"]) { 1 } else if has(&["intermediate", "medial"]) { 2 } else if has(&["distal"]) { 3 } else { n };
	for (w, f) in [("thumb", "thumb"), ("index", "index"), ("middle", "middle"), ("pinky", "pinky"), ("little", "pinky")] {
		if stem.contains(w) {
			return Some((f, joint));
		}
	}
	if stem == "ring" || has(&["handring", "fring", "ringfinger", "fingerring", "ringproximal", "ringintermediate", "ringdistal", "ringmedial"]) {
		return Some(("ring", joint));
	}
	Some((
		if has(&["toe"]) || stem == "ball" {
			"toe"
		} else if has(&["foot", "ankle"]) {
			"foot"
		} else if has(&["forearm", "lowerarm", "lowarm", "armlower", "elbow"]) {
			"forearm"
		} else if has(&["hand", "wrist"]) {
			"hand"
		} else if has(&["shldr"]) {
			"upper_arm"
		} else if has(&["shoulder", "clavicle", "collar"]) {
			"shoulder"
		} else if has(&["arm"]) && !has(&["armature"]) {
			"upper_arm"
		} else if has(&["thigh", "upleg", "upperleg", "legupper"]) {
			"thigh"
		} else if has(&["shin", "calf", "lowerleg", "lowleg", "leglower", "knee"]) || stem == "leg" {
			"shin"
		} else if stem == "hip" && names::side_of(name) != 0 {
			"thigh"
		} else if ["hips", "hip", "pelvis"].contains(&stem) {
			"hips"
		} else if has(&["neck"]) {
			"neck"
		} else if stem == "head" {
			"head"
		} else if ["root", "reference", "master", "trajectory", "origin"].contains(&stem) {
			"root"
		} else if stem == "jaw" || stem == "eye" || stem == "tail" {
			["jaw", "eye", "tail"].into_iter().find(|w| *w == stem).unwrap()
		} else {
			return None;
		},
		n,
	))
}
/// Parts whose bones point along a limb: a different direction at rest is a different posture. Other bones are often
/// just drawn another way.
fn limb(p: &str) -> bool {
	matches!(p, "upper_arm" | "forearm" | "hand" | "thumb" | "index" | "middle" | "ring" | "pinky" | "thigh" | "shin" | "tail")
}
struct Body {
	parts: Vec<Option<Part>>,
	by: BTreeMap<Part, usize>,
}
impl Body {
	fn new(rig: &Rig) -> Body {
		let mut parts: Vec<Option<Part>> = rig.names.iter().map(|n| part(n).map(|(w, i)| (w, names::side_of(n), i))).collect();
		let find = |parts: &[Option<Part>], w: &str| parts.iter().any(|p| p.is_some_and(|p| p.0 == w));
		// joint names: the shoulder is where the arm begins, and the collar what others call shoulder
		if !find(&parts, "upper_arm") {
			for i in 0..rig.len() {
				let up = rig.parent[i];
				if up != NONE && parts[i].is_some_and(|p| p.0 == "forearm")
					&& let Some(p) = &mut parts[up as usize]
				{
					p.0 = "upper_arm";
				}
			}
		}
		let mut chain = |what: &'static str| {
			let mut l: Vec<usize> = (0..rig.len()).filter(|i| parts[*i].is_some_and(|p| p.0 == what)).collect();
			l.sort_by_key(|i| (rig.depth[*i], !rig.deform[*i]));
			l.dedup_by_key(|i| rig.depth[*i]);
			parts.iter_mut().filter(|p| p.is_some_and(|p| p.0 == what)).for_each(|p| *p = None);
			for (n, i) in l.iter().enumerate() {
				parts[*i] = Some((what, 0, n as u32));
			}
			l
		};
		let mut spine = chain("spine");
		chain("neck");
		chain("tail");
		// one long chain of numbered bones, as metarigs have it: hips, back, neck and head
		if !find(&parts, "head") && spine.len() >= 6 {
			parts[spine.pop().unwrap()] = Some(("head", 0, 0));
			let at = spine.len() - 2;
			for (n, i) in spine.split_off(at).into_iter().enumerate() {
				parts[i] = Some(("neck", 0, n as u32));
			}
		}
		if !find(&parts, "hips")
			&& let Some(p) = (0..rig.len()).find(|i| parts[*i].is_some_and(|p| p.0 == "thigh")).map(|i| rig.parent[i]).filter(|p| *p != NONE)
		{
			// the bone the legs hang on
			let first = spine.first().copied().filter(|s| rig.chain(p as usize, 0).contains(&(*s as u32)));
			let i = first.unwrap_or(p as usize);
			parts[i] = Some(("hips", 0, 0));
			spine.retain(|s| *s != i);
			spine.iter().enumerate().for_each(|(n, i)| parts[*i] = Some(("spine", 0, n as u32)));
		}
		// fingers count from 1 whatever their names say; other limbs exist once
		let mut by: BTreeMap<Part, usize> = BTreeMap::new();
		for i in rig.order.iter().map(|i| *i as usize) {
			let Some(p) = &mut parts[i] else { continue };
			match p.0 {
				"spine" | "neck" | "tail" => {}
				"thumb" | "index" | "middle" | "ring" | "pinky" => {
					let up = rig.parent[i];
					let above = by.iter().find(|b| *b.1 as u32 == up && b.0.0 == p.0 && b.0.1 == p.1).map(|b| b.0.2);
					p.2 = above.map_or(1, |n| n + 1);
				}
				_ => p.2 = 0,
			}
			if by.get(p).is_some_and(|o| rig.deform[*o] || !rig.deform[i]) {
				parts[i] = None;
			} else {
				by.insert(*p, i);
			}
		}
		Body { parts, by }
	}
	fn get(&self, w: &'static str, side: i32) -> Option<usize> {
		self.by.get(&(w, side, 0)).copied()
	}
	fn list(&self, w: &str) -> Vec<usize> {
		self.by.iter().filter(|b| b.0.0 == w).map(|b| *b.1).collect()
	}
	/// Axes of the figure at rest in the space of its armature: X to its left, Z up, so that it looks along -Y.
	fn axes(&self, rig: &Rig) -> Quat {
		let at = |i: usize| rig.rest[i].w_axis.truncate();
		let low = self.get("hips", 0).or(self.list("spine").first().copied());
		let high = self.get("head", 0).or(self.list("neck").last().copied()).or(self.list("spine").last().copied());
		let up = match (low, high) {
			(Some(a), Some(b)) => rig.rest[b].transform_point3(Vec3::Y * rig.length[b]) - at(a),
			_ => Vec3::Z,
		};
		let left: Vec3 = self.by.iter().filter(|b| b.0.1 == 1).filter_map(|(p, i)| Some(at(*i) - at(*self.by.get(&(p.0, -1, p.2))?))).sum();
		// rigs are built along the axes; a head carried forwards is no reason to tilt everything
		let snap = |v: Vec3, or: Vec3| {
			let v = v.normalize_or(or);
			[Vec3::X, Vec3::Y, Vec3::Z].iter().flat_map(|a| [*a, -*a]).find(|a| a.dot(v) > 0.94).unwrap_or(v)
		};
		let z = snap(up, Vec3::Z);
		let x = left - z * z.dot(left);
		let x = snap(x, if z.x.abs() < 0.9 { Vec3::X } else { Vec3::Y });
		let x = (x - z * z.dot(x)).normalize_or(z.any_orthonormal_vector());
		Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z))
	}
	/// How high the hips are over the feet, or how long the back is.
	fn size(&self, rig: &Rig, up: Vec3) -> f32 {
		let at = |i: usize| rig.rest[i].w_axis.truncate().dot(up);
		let hips = self.get("hips", 0);
		let feet: Vec<f32> = self.list("foot").into_iter().chain(self.list("shin")).map(|i| at(i).min(rig.rest[i].transform_point3(Vec3::Y * rig.length[i]).dot(up))).collect();
		match hips {
			Some(h) if !feet.is_empty() => at(h) - feet.iter().copied().fold(f32::MAX, f32::min),
			_ => rig.rest.iter().zip(&rig.length).map(|(m, l)| m.transform_point3(Vec3::Y * *l)).fold(0.0, |a: f32, p| a.max(p.distance(rig.rest[0].w_axis.truncate()))),
		}
	}
}
/// For bones of the target the bone of the source that is the same part.
fn guess(a: &Rig, b: &Rig) -> Vec<(usize, usize)> {
	let (from, to) = (Body::new(a), Body::new(b));
	let mut out = Vec::new();
	for w in ["spine", "neck", "tail"] {
		let (s, t) = (from.list(w), to.list(w));
		if s.is_empty() {
			continue;
		}
		// turns are taken over as they are in the end, so a back of three bones can follow one of five
		for (k, i) in t.iter().enumerate() {
			let j = ((k + 1) * s.len()).div_ceil(t.len()) - 1;
			out.push((*i, s[j.min(s.len() - 1)]));
		}
	}
	for (i, p) in to.parts.iter().enumerate() {
		if out.iter().any(|x| x.0 == i) {
			continue;
		}
		let same = || a.bone(&b.names[i]).filter(|_| !b.names[i].starts_with("mch"));
		let j = match p {
			Some(p) => from.by.get(p).copied(),
			None => same(),
		};
		if let Some(j) = j {
			out.push((i, j));
		}
	}
	out.sort();
	out
}
fn named(a: &Rig, b: &Rig, l: &[(usize, usize)]) -> BTreeMap<String, String> {
	l.iter().map(|(i, j)| (b.names[*i].clone(), a.names[*j].clone())).collect()
}

fn guess_map(s: &mut Session, a: GuessMap) -> Result<Json> {
	let (_, x) = armature(s, &a.source)?;
	let (_, y) = armature(s, &a.target)?;
	let (x, y) = (super::rig(s, x)?, super::rig(s, y)?);
	let l = guess(&x, &y);
	let rest = |r: &Rig, on: &dyn Fn(usize) -> bool| -> Vec<String> { (0..r.len()).filter(|i| r.deform[*i] && !on(*i)).map(|i| r.names[i].clone()).collect() };
	Ok(json!({ "map": named(&x, &y, &l), "source_left_over": rest(&x, &|j| l.iter().any(|p| p.1 == j)), "target_left_over": rest(&y, &|i| l.iter().any(|p| p.0 == i)) }))
}

// ---- switches

/// Property that says how much a constraint counts, when a driver reads one.
fn switch_of(doc: &Document, o: Id<Object>, bone: &str, con: usize) -> Option<Slot> {
	let of = DataRef::from(o);
	let p: Vec<String> = ["pose", bone, "constraints", &con.to_string(), "influence"].map(String::from).to_vec();
	let path = keys::canon(doc, of, &p);
	let x = doc.objects.get(o)?;
	let d = x.anim.drivers.iter().find(|d| !d.mute && (d.path == path || d.path == p.join("/")))?;
	let v = d.vars.iter().find(|v| v.kind.is_empty() || v.kind == "property")?;
	keys::slots(doc, &r3d_anim::plan::own_path(doc, of, &v.path)).ok()?.into_iter().next()
}
/// What a driver of a bone's own channels reads: foot roll and the like.
fn rolls(doc: &Document, o: Id<Object>, bones: &[String]) -> Vec<Slot> {
	let Some(x) = doc.objects.get(o) else { return Vec::new() };
	let mut out: Vec<Slot> = Vec::new();
	for d in x.anim.drivers.iter().filter(|d| !d.mute) {
		let p = reflect::split(&d.path);
		if p.len() < 3 || p[0] != "pose" || p[2] == "constraints" || !bones.contains(&p[1]) {
			continue;
		}
		for v in d.vars.iter().filter(|v| v.kind.is_empty() || v.kind == "property") {
			out.extend(keys::slots(doc, &r3d_anim::plan::own_path(doc, o.into(), &v.path)).unwrap_or_default().into_iter().filter(|s| !out.contains(s)).collect::<Vec<_>>());
		}
	}
	out
}
/// A chain with IK and everything that belongs to it.
struct Limb {
	owner: usize,
	con: usize,
	/// upper bone first
	chain: Vec<usize>,
	switch: Option<Slot>,
	goal: usize,
	/// the control on top of the goal
	ctrl: usize,
	pole: Option<usize>,
	pole_angle: f32,
	/// bones that turn with helpers while IK is on, and those helpers
	followers: Vec<(usize, usize)>,
	rolls: Vec<Slot>,
}
fn limbs(doc: &Document, o: Id<Object>, rig: &Rig) -> Vec<Limb> {
	let mut out = Vec::new();
	let x = doc.objects.get(o).unwrap();
	let own = |c: &Constraint| if c.target == o { rig.bone(&c.subtarget) } else { None };
	for (bone, p) in &x.pose {
		let Some(owner) = rig.bone(bone) else { continue };
		for (con, c) in p.constraints.iter().enumerate().filter(|c| c.1.kind == "ik" && !c.1.mute) {
			let Some(goal) = own(c) else { continue };
			let count = c.params.get("chain_count").and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
			let chain: Vec<usize> = rig.chain(owner, count).iter().map(|i| *i as usize).collect();
			let above = rig.chain(chain[0], 0);
			let mut ctrl = goal;
			while rig.parent[ctrl] != NONE && !above.contains(&rig.parent[ctrl]) {
				ctrl = rig.parent[ctrl] as usize;
			}
			let switch = switch_of(doc, o, bone, con);
			let mut followers = Vec::new();
			for (b, q) in &x.pose {
				for (k, c) in q.constraints.iter().enumerate().filter(|c| matches!(c.1.kind.as_str(), "copy_rotation" | "copy_transforms") && !c.1.mute) {
					if let (Some(i), Some(t)) = (rig.bone(b), own(c))
						&& switch.is_some()
						&& switch_of(doc, o, b, k) == switch
					{
						followers.push((i, t));
					}
				}
			}
			followers.sort_by_key(|f| rig.depth[f.0]);
			let helpers: Vec<String> = {
				let all = followers.iter().map(|f| f.1).chain([goal]);
				let mut l: Vec<u32> = all.flat_map(|t| rig.chain(t, 0)).filter(|i| rig.chain(*i as usize, 0).contains(&(ctrl as u32)) && *i != ctrl as u32).collect();
				l.sort();
				l.dedup();
				l.iter().map(|i| rig.names[*i as usize].clone()).collect()
			};
			let pole = c.params.get("pole_target").and_then(Value::as_ref).filter(|r| r.id() == Some(o)).and_then(|_| rig.bone(c.params.get("pole_subtarget")?.as_str()?));
			out.push(Limb { owner, con, chain, switch, goal, ctrl, pole, pole_angle: c.params.get("pole_angle").and_then(Value::as_f64).unwrap_or(0.0) as f32, followers, rolls: rolls(doc, o, &helpers) });
		}
	}
	out
}
fn turn(m: Mat4) -> Quat {
	Quat::from_mat3(&decompose(m).1)
}
fn put_turn(m: Mat4, q: Quat, at: Vec3) -> Mat4 {
	let s = decompose(m).0;
	Mat4::from_scale_rotation_translation(s, q, at)
}
/// New channels for one limb at one moment, so that it looks the same after switching. `d` is the document at that
/// moment and is changed along the way.
fn switched(d: &mut Document, plan: &Plan, o: Id<Object>, rig: &Rig, l: &Limb, ik: bool) -> Vec<(usize, Mat4)> {
	let bones = |d: &Document| World::new(d).poses.get(&o).map(|p| p.bones.clone()).unwrap_or_default();
	let p = bones(d);
	if p.is_empty() {
		return Vec::new();
	}
	if !ik {
		let mut list: Vec<usize> = l.chain.iter().copied().chain(l.followers.iter().map(|f| f.0)).collect();
		list.sort_by_key(|i| rig.depth[*i]);
		list.dedup();
		return list.into_iter().map(|i| (i, solve::inverse(rig, &p, i, p[i]))).collect();
	}
	let mut out: Vec<(usize, Mat4)> = Vec::new();
	let mut set = |d: &mut Document, now: &[Mat4], i: usize, m: Mat4| {
		let c = solve::inverse(rig, now, i, m);
		keys::set_channels(d.objects.get_mut(o).unwrap().pose.entry(rig.names[i].clone()).or_default(), c);
		out.push((i, c));
	};
	let t = d.active_scene().frame;
	let tip = *l.chain.last().unwrap();
	let end = l.followers.iter().find(|f| rig.parent[f.0] == tip as u32).copied();
	// rolling helpers go back to rest: the control has the whole turn
	keys::write(d, &l.rolls.iter().map(|s| (s.clone(), 0.0)).collect::<Vec<_>>());
	if let Some(s) = &l.switch {
		keys::write(d, &[(s.clone(), 1.0)]);
	} else {
		d.objects.get_mut(o).unwrap().pose.get_mut(&rig.names[l.owner]).unwrap().constraints[l.con].influence = 1.0;
	}
	plan.follow(d, t);
	let tail = solve::tail(rig, &p, tip);
	let m = match end {
		Some((f, _)) => p[f] * rig.inv[f] * rig.rest[l.ctrl],
		None => {
			let q = bones(d);
			let mut m = q[l.ctrl];
			m.w_axis += (tail - q[l.goal].w_axis.truncate()).extend(0.0);
			m
		}
	};
	set(d, &p, l.ctrl, m);
	let now = bones(d);
	for (f, h) in &l.followers {
		let want = turn(p[*f]) * turn(rig.rest[*f]).inverse() * turn(rig.rest[*h]);
		if Some(*f) != end.map(|e| e.0) && turn(now[*h]).angle_between(want) > 1e-4 {
			set(d, &now, *h, put_turn(now[*h], want, now[*h].w_axis.truncate()));
		}
	}
	if let Some(k) = l.pole
		&& l.chain.len() > 1
	{
		let line = |p: &[Mat4], e: Vec3| {
			let a = p[l.chain[0]].w_axis.truncate();
			let j = p[l.chain[l.chain.len() / 2]].w_axis.truncate();
			let dir = (e - a).normalize_or(Vec3::Y);
			(dir, j, j - a - dir * dir.dot(j - a), a.distance(e))
		};
		let (rd, rj, _, _) = line(&rig.rest, solve::tail(rig, &rig.rest, tip));
		let to = rig.rest[k].w_axis.truncate() - rj;
		let (dir, j, off, long) = line(&p, tail);
		let out = if off.length() > 2e-3 * long {
			off.normalize()
		} else {
			// a straight limb: the upper bone still knows where its front is
			let c = l.chain[0];
			let v = turn(p[c]) * turn(rig.rest[c]).inverse() * (to - rd * rd.dot(to));
			(v - dir * dir.dot(v)).normalize_or(dir.any_orthonormal_vector())
		};
		let out = Quat::from_axis_angle(dir, -l.pole_angle) * out;
		let now = bones(d);
		let mut m = now[k];
		m.w_axis = (j + out * to.length()).extend(1.0);
		set(d, &now, k, m);
	}
	out
}
/// Switch limbs over a range with keys, or at the present frame.
fn snap_limbs(s: &mut Session, o: Id<Object>, rig: &Rig, list: &[Limb], ik: bool, frames: Option<&[f64]>) -> Result<usize> {
	let plan = Plan::new(&s.doc);
	let value = if ik { 1.0 } else { 0.0 };
	let mut n = 0;
	for l in list {
		match frames {
			None => {
				let mut d = s.doc.clone();
				let new: Vec<(String, Mat4)> = switched(&mut d, &plan, o, rig, l, ik).into_iter().map(|(i, m)| (rig.names[i].clone(), m)).collect();
				let mut props: Vec<(Slot, f64)> = l.switch.iter().map(|s| (s.clone(), value)).collect();
				if ik {
					props.extend(l.rolls.iter().map(|s| (s.clone(), 0.0)));
				}
				if l.switch.is_none() {
					s.doc.objects.get_mut(o).unwrap().pose.get_mut(&rig.names[l.owner]).unwrap().constraints[l.con].influence = value as f32;
				}
				keys::write(&mut s.doc, &props);
				n += super::pose::store(s, o, &new)?;
				if keys::auto_on(&s.doc) {
					let frame = s.doc.active_scene().frame;
					n += keys::put(&mut s.doc, &props, &How { frame, ..Default::default() })?.0;
				}
				let t = s.doc.active_scene().frame;
				plan.follow(&mut s.doc, t);
			}
			Some(list) => {
				let doc = &s.doc;
				let rows: Vec<Vec<(usize, Mat4)>> = list.par_iter().map(|t| switched(&mut at_frame(&plan, doc, *t), &plan, o, rig, l, ik)).collect();
				let mut bones: Vec<usize> = rows.iter().flatten().map(|r| r.0).collect();
				bones.sort();
				bones.dedup();
				for i in bones {
					let mut last = Mat4::IDENTITY;
					let ms: Vec<Mat4> = rows
						.iter()
						.map(|r| {
							last = r.iter().find(|x| x.0 == i).map_or(last, |x| x.1);
							last
						})
						.collect();
					n += keys::lay_bone(&mut s.doc, o, &rig.names[i], list, &ms, "loc rot", Interp::Linear)?;
				}
				for r in l.rolls.iter().filter(|_| ik) {
					keys::lay(&mut s.doc, r, &[list[0], *list.last().unwrap()], &[0.0, 0.0], Interp::Linear)?;
				}
				match &l.switch {
					Some(w) => {
						keys::lay(&mut s.doc, w, &[list[0], *list.last().unwrap()], &[value, value], Interp::Constant)?;
					}
					None => s.doc.objects.get_mut(o).unwrap().pose.get_mut(&rig.names[l.owner]).unwrap().constraints[l.con].influence = value as f32,
				}
			}
		}
	}
	keys::refresh(&mut s.doc, if frames.is_some() { vec![o.into()] } else { vec![] });
	let f = s.doc.active_scene().frame;
	Plan::new(&s.doc).follow(&mut s.doc, f);
	Ok(n)
}
fn snap(s: &mut Session, a: Snap) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let rig = super::rig(s, arm)?;
	let ik = match a.to.as_str() {
		"ik" => true,
		"fk" => false,
		t => bail!("to: '{t}' is not one of ik, fk"),
	};
	let mut list = limbs(&s.doc, o, &rig);
	if list.is_empty() {
		bail!("no bone of '{}' has an ik constraint with a bone as its target; pose.add_ik and rig.humanoid make them", s.doc.objects.get(o).unwrap().name);
	}
	let on: Vec<usize> = match super::pose::picked(s, o, &rig, &a.bones) {
		Ok(l) => l,
		Err(e) if !a.bones.is_empty() => return Err(e),
		Err(_) => Vec::new(),
	};
	if !on.is_empty() {
		list.retain(|l| {
			let mine: Vec<usize> = l.chain.iter().copied().chain([l.owner, l.goal, l.ctrl]).chain(l.pole).chain(l.followers.iter().flat_map(|f| [f.0, f.1])).collect();
			on.iter().any(|i| mine.contains(i))
		});
		if list.is_empty() {
			bail!("none of these bones belongs to a limb with IK");
		}
	}
	let sc = s.doc.active_scene();
	let frames = (a.from.is_some() || a.until.is_some()).then(|| range(a.from.unwrap_or(sc.frame_start as f64), a.until.unwrap_or(sc.frame_end as f64), 1.0)).transpose()?;
	let n = snap_limbs(s, o, &rig, &list, ik, frames.as_deref())?;
	Ok(json!({ "limbs": list.iter().map(|l| rig.names[l.owner].clone()).collect::<Vec<_>>(), "keys": n }))
}
pub fn range(from: f64, to: f64, step: f64) -> Result<Vec<f64>> {
	let n = ((to - from) / step.max(1e-3) + 1e-6).floor();
	if !(0.0..=1e6).contains(&n) {
		bail!("the range from {from} to {to} in steps of {step} cannot be sampled");
	}
	Ok((0..=n as i64).map(|i| from + i as f64 * step.max(1e-3)).collect())
}

// ---- retargeting

fn retarget(s: &mut Session, a: Retarget) -> Result<Json> {
	if a.source.is_empty() {
		bail!("name the armature object that has the motion with `source`");
	}
	let (src, sa) = armature(s, &a.source)?;
	let (dst, da) = armature(s, &a.target)?;
	if src == dst {
		bail!("source and target are the same armature; make the one that gets the motion active, or name it with `target`");
	}
	if !["hips", "root", "none"].contains(&a.root_motion.as_str()) {
		bail!("root_motion: '{}' is not one of hips, root, none", a.root_motion);
	}
	let (from, to) = (super::rig(s, sa)?, super::rig(s, da)?);
	let mut map = if a.guess { guess(&from, &to) } else { Vec::new() };
	for (t, f) in &a.map {
		let i = to.bone(t).ok_or_else(|| anyhow!("map: the target has no bone '{t}'"))?;
		map.retain(|m| m.0 != i);
		if !f.is_empty() {
			map.push((i, from.bone(f).ok_or_else(|| anyhow!("map: the source has no bone '{f}'"))?));
		}
	}
	if map.is_empty() {
		bail!("the names do not tell which bones belong together; say it with `map`: {{ target bone: source bone }}");
	}
	let mut doc = s.doc.clone();
	if !a.action.is_empty() {
		let act = super::action_named(s, &a.action)?;
		let x = doc.anim_mut(src.into()).unwrap();
		(x.action, x.nla, x.tweak) = (act, Vec::new(), None);
	}
	let anim = doc.anim(src.into()).unwrap().clone();
	let span = doc.actions.get(anim.action).and_then(|x| x.curves.iter().filter_map(r3d_anim::curve::range).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))));
	let sc = s.doc.active_scene();
	let (lo, hi) = span.unwrap_or((sc.frame_start as f64, sc.frame_end as f64));
	let list = range(a.from.unwrap_or(lo), a.to.unwrap_or(hi), a.step)?;
	let (bf, bt) = (Body::new(&from), Body::new(&to));
	let hips = bt.get("hips", 0).filter(|h| map.iter().any(|m| m.0 == *h)).or_else(|| map.iter().map(|m| m.0).min_by_key(|i| to.depth[*i])).unwrap();
	let mover = map.iter().find(|m| m.0 == hips).unwrap().1;

	let plan = Plan::new(&doc);
	let first = World::new(&at_frame(&plan, &doc, list[0])).matrix(src);
	let world_turn = turn(first);
	let (qs, qt) = (world_turn * bf.axes(&from), bt.axes(&to));
	// from the world of the source to the space of the target
	let across = qt * qs.inverse();
	let grow = decompose(first).0.abs().element_sum() / 3.0;
	let scale = a.scale.unwrap_or_else(|| {
		let (x, y) = (bf.size(&from, bf.axes(&from) * Vec3::Z) * grow, bt.size(&to, qt * Vec3::Z));
		if x > 1e-6 && y > 1e-6 { y / x } else { 1.0 }
	});
	let up = qt * Vec3::Z;
	let root = if a.root_motion == "root" {
		let r = bt.get("root", 0).filter(|r| *r != hips && to.chain(hips, 0).contains(&(*r as u32))).or_else(|| to.chain(hips, 0).first().map(|r| *r as usize).filter(|r| *r != hips));
		Some(r.ok_or_else(|| anyhow!("the target has no bone above '{}' that could carry the way through the scene", to.names[hips]))?)
	} else {
		None
	};
	map.retain(|m| Some(m.0) != root);
	// turns the target needs before it stands like the source
	let mut turns = vec![None; to.len()];
	for (i, j) in &map {
		let rest = turn(to.rest[*i]);
		let same = a.match_rest && bt.parts[*i].is_none_or(|p| limb(p.0));
		let (y, w) = (rest * Vec3::Y, across * world_turn * turn(from.rest[*j]) * Vec3::Y);
		// a bone without a known part may just be drawn the other way
		let fix = if same && (bt.parts[*i].is_some() || y.dot(w) > 0.5) { crate::constraint::arc(y, w, rest * Vec3::X) } else { Quat::IDENTITY };
		turns[*i] = Some((*j, (world_turn * turn(from.rest[*j])).inverse(), fix * rest));
	}
	// where the hips of the source are over time
	let seen: Vec<(Mat4, Vec<Mat4>)> = list
		.par_iter()
		.map(|t| {
			let d = at_frame(&plan, &doc, *t);
			let w = World::new(&d);
			(w.matrix(src), w.poses.get(&src).map(|p| p.bones.clone()).unwrap_or_default())
		})
		.collect();
	if seen.iter().any(|s| s.1.len() != from.len()) {
		bail!("'{}' has no pose", a.source);
	}
	let start = first.transform_point3(from.rest[mover].w_axis.truncate());
	let mut way: Vec<Vec3> = seen.iter().map(|(w, p)| across * (w.transform_point3(p[mover].w_axis.truncate()) - start) * scale).collect();
	let mut ground = vec![Vec3::ZERO; way.len()];
	let flat = |v: Vec3| v - up * up.dot(v);
	match a.root_motion.as_str() {
		"root" => {
			for (w, g) in way.iter().zip(&mut ground) {
				*g = flat(*w);
			}
		}
		"none" if way.len() > 1 => {
			let (a, b) = (flat(way[0]), flat(way[way.len() - 1]));
			let n = (way.len() - 1) as f32;
			way.iter_mut().enumerate().for_each(|(i, w)| *w -= a.lerp(b, i as f32 / n));
		}
		_ => {}
	}
	let other = s.doc.objects.get(dst).unwrap().clone();
	let ch = solve::channels(&other, &to);
	let rows: Vec<Vec<Mat4>> = seen
		.par_iter()
		.zip(way.par_iter().zip(&ground))
		.map(|((w, p), (way, ground))| {
			let mut pose = vec![Mat4::IDENTITY; to.len()];
			let mut out = vec![Mat4::IDENTITY; to.len()];
			let world = turn(*w);
			for i in to.order.iter().map(|i| *i as usize) {
				if Some(i) == root {
					pose[i] = Mat4::from_translation(*ground) * solve::forward(&to, &pose, i, None);
				} else if let Some((j, back, rest)) = turns[i] {
					let d = across * (world * turn(p[j]) * back) * across.inverse();
					let base = solve::forward(&to, &pose, i, None);
					let at = if i == hips { to.rest[i].w_axis.truncate() + *way } else { base.w_axis.truncate() };
					pose[i] = put_turn(base, (d * rest).normalize(), at);
				} else {
					pose[i] = solve::forward(&to, &pose, i, ch[i]);
					continue;
				}
				out[i] = solve::inverse(&to, &pose, i, pose[i]);
			}
			out
		})
		.collect();
	// what else would turn these bones has to rest
	let mut off: Vec<Slot> = Vec::new();
	let mut quiet: Vec<String> = Vec::new();
	for (i, _) in &map {
		let n = &to.names[*i];
		let k = other.pose.get(n).map_or(0, |p| p.constraints.len());
		for c in (0..k).filter(|c| !other.pose[n].constraints[*c].mute) {
			match switch_of(&s.doc, dst, n, c) {
				Some(w) => if !off.contains(&w) { off.push(w) },
				None => {
					s.doc.objects.get_mut(dst).unwrap().pose.get_mut(n).unwrap().constraints[c].influence = 0.0;
					quiet.push(format!("{n}: {}", other.pose[n].constraints[c].name));
				}
			}
		}
	}
	let was = s.doc.actions.get(anim.action).map_or("Motion".to_string(), |x| x.name.clone());
	let name = if a.name.is_empty() { format!("{was}_{}", other.name) } else { a.name.clone() };
	let act = s.doc.actions.add(Action { name, ..Default::default() });
	let x = s.doc.anim_mut(dst.into()).unwrap();
	(x.action, x.tweak) = (act, None);
	keys::write(&mut s.doc, &off.iter().map(|s| (s.clone(), 0.0)).collect::<Vec<_>>());
	let mut n = 0;
	for i in map.iter().map(|m| m.0).chain(root) {
		let ms: Vec<Mat4> = rows.iter().map(|r| r[i]).collect();
		let set = if Some(i) == root { "loc" } else if i == hips { "loc rot" } else { "rot" };
		n += keys::lay_bone(&mut s.doc, dst, &to.names[i], &list, &ms, set, Interp::Linear)?;
	}
	let mut limbs_on = Vec::new();
	if a.ik {
		let l: Vec<Limb> = limbs(&s.doc, dst, &to).into_iter().filter(|l| l.switch.as_ref().is_some_and(|w| off.contains(w))).collect();
		n += snap_limbs(s, dst, &to, &l, true, Some(&list))?;
		limbs_on = l.iter().map(|l| to.names[l.owner].clone()).collect();
	}
	if a.tolerance > 0.0 {
		n = 0;
		for c in &mut s.doc.actions.get_mut(act).unwrap().curves {
			let all: Vec<usize> = (0..c.keys.len()).collect();
			edit::decimate(c, &all, a.tolerance);
			n += c.keys.len();
		}
	}
	keys::refresh(&mut s.doc, [dst.into()]);
	let left: Vec<&String> = (0..to.len()).filter(|i| to.deform[*i] && !map.iter().any(|m| m.0 == *i)).map(|i| &to.names[i]).collect();
	Ok(json!({
		"action": s.doc.actions.get(act).unwrap().name, "frames": list.len(), "keys": n, "scale": scale, "map": named(&from, &to, &map), "not_mapped": left,
		"switched_off": off.iter().map(|w| keys::full(&s.doc, w.of, &w.path)).chain(quiet).collect::<Vec<_>>(), "ik": limbs_on,
	}))
}

pub fn register(r: &mut Registry) {
	r.add::<GuessMap, _, _>("rig.guess_map", "Guess Bone Map", "Which bones of two armatures are the same part of the body, by their names (Mixamo, Unreal, Unity, 3ds Max, Rigify, BVH and others).", guess_map).no_undo();
	r.add::<Retarget, _, _>("rig.retarget", "Retarget Motion", "Give the motion of one armature to another one with other names, proportions and rest pose, as a new action.", retarget).menu("Pose/Animation").poll(need_armature);
	r.add::<Snap, _, _>("rig.snap", "Snap IK/FK", "Switch limbs between IK and FK without a visible change, at this frame or over a range.", snap).menu("Pose/Inverse Kinematics").poll(need_armature);
}
