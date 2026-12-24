//! Changes to the bones of an armature at rest, and to everything that knows bones by name.
use crate::names;
use glam::{Mat3, Mat4, Quat, Vec3};
use r3d_core::reflect::{seg, split};
use r3d_core::rename::join;
use r3d_core::*;
use rustc_hash::FxHashMap;

/// Mirror image in the YZ plane.
pub const FLIP: Vec3 = Vec3::new(-1.0, 1.0, 1.0);

/// Roll that turns the Z axis of a bone as near to `z` as it gets; None when `z` runs along the bone.
pub fn roll_to(head: Vec3, tail: Vec3, z: Vec3) -> Option<f32> {
	let m = Mat3::from_mat4(Bone { head, tail, ..Default::default() }.rest());
	let p = z - m.y_axis * z.dot(m.y_axis);
	(p.length_squared() > 1e-8 * z.length_squared()).then(|| m.z_axis.cross(p).dot(m.y_axis).atan2(m.z_axis.dot(p)))
}
/// Move the ends of a bone. It does not spin: its axes take the shortest turn to the new direction.
pub fn set_ends(b: &mut Bone, head: Vec3, tail: Vec3) {
	let z = b.rest().z_axis.truncate();
	let (d, e) = ((b.tail - b.head).normalize_or(Vec3::Y), (tail - head).normalize_or(Vec3::Y));
	let q = if d.dot(e) < -0.99999 { Quat::from_axis_angle(z, std::f32::consts::PI) } else { Quat::from_rotation_arc(d, e) };
	(b.head, b.tail) = (head, tail);
	b.roll = roll_to(head, tail, q * z).unwrap_or(b.roll);
}
/// Move a whole bone with a matrix, roll included.
pub fn transform(b: &mut Bone, m: Mat4) {
	let z = m.transform_vector3(b.rest().z_axis.truncate());
	(b.head, b.tail) = (m.transform_point3(b.head), m.transform_point3(b.tail));
	b.roll = roll_to(b.head, b.tail, z).unwrap_or(b.roll);
	let s = m.determinant().abs().cbrt();
	for r in [&mut b.head_radius, &mut b.tail_radius, &mut b.envelope_distance] {
		*r *= s;
	}
}
/// Ends of bones that are one point have one number: tails come first, then the heads that stand alone.
pub fn joints(a: &Armature) -> (Vec<usize>, Vec<usize>) {
	let n = a.bones.len();
	let at: FxHashMap<&str, usize> = a.bones.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
	let head = a.bones.iter().enumerate().map(|(i, b)| if b.connected { at.get(b.parent.as_str()).copied().unwrap_or(n + i) } else { n + i }).collect();
	(head, (0..n).collect())
}
/// Which joints are selected.
pub fn selected_joints(a: &Armature) -> Vec<bool> {
	let (h, t) = joints(a);
	let mut on = vec![false; 2 * a.bones.len()];
	for (i, b) in a.bones.iter().enumerate().filter(|b| !b.1.hidden) {
		on[h[i]] |= b.selected || b.select_head;
		on[t[i]] |= b.selected || b.select_tail;
	}
	on
}
pub fn joint_at(a: &Armature, j: usize) -> Vec3 {
	let n = a.bones.len();
	if j < n { a.bones[j].tail } else { a.bones[j - n].head }
}
/// Heads of connected bones back onto the tails of their parents, after either was moved.
pub fn settle(a: &mut Armature) {
	let tails: FxHashMap<String, Vec3> = a.bones.iter().map(|b| (b.name.clone(), b.tail)).collect();
	for b in a.bones.iter_mut().filter(|b| b.connected) {
		match tails.get(&b.parent) {
			Some(t) if *t != b.head => set_ends(b, *t, b.tail),
			None => b.connected = false,
			_ => {}
		}
	}
}
/// The bones on the other side follow, unless they were changed themselves.
pub fn mirror_edit(a: &mut Armature, changed: &[usize]) {
	for &i in changed {
		let other = names::flip(&a.bones[i].name);
		let Some(j) = a.bone_index(&other).filter(|j| *j != i && !changed.contains(j)) else { continue };
		let b = &a.bones[i];
		let (h, t, z) = (b.head * FLIP, b.tail * FLIP, b.rest().z_axis.truncate() * FLIP);
		let r = [b.head_radius, b.tail_radius, b.envelope_distance];
		let c = &mut a.bones[j];
		(c.head, c.tail, [c.head_radius, c.tail_radius, c.envelope_distance]) = (h, t, r);
		c.roll = roll_to(h, t, z).unwrap_or(c.roll);
	}
}
pub fn free_name(a: &Armature, want: &str) -> String {
	names::unique(want, |n| a.bone(n).is_some())
}
/// Objects that show this armature.
pub fn users(doc: &Document, arm: Id<Armature>) -> Vec<Id<Object>> {
	doc.objects.iter().filter(|o| o.1.data_id::<Armature>() == Some(arm)).map(|o| o.0).collect()
}

/// Parameter that holds the bone belonging to a parameter that holds an object.
fn partner(k: &str) -> Option<String> {
	(k.contains("target") || k.contains("object")).then(|| k.replace("target", "subtarget").replace("object", "subtarget"))
}
fn points(v: &Value, of: &[Id<Object>]) -> bool {
	v.as_ref().and_then(|r| r.id::<Object>()).is_some_and(|o| of.contains(&o))
}
/// Every place where a constraint names a bone of one of these objects.
pub fn bones_in(c: &mut Constraint, of: &[Id<Object>], mut f: impl FnMut(&mut String)) {
	if of.contains(&c.target) {
		f(&mut c.subtarget);
	}
	let keys: Vec<String> = c.params.iter().filter(|(_, v)| points(v, of)).filter_map(|(k, _)| partner(k)).collect();
	for k in keys {
		if let Some(Value::Str(s)) = c.params.get_mut(&k) {
			f(s);
		}
	}
}
/// Rename bones, all at once (so that two can swap their names), wherever these names are used: poses, constraints,
/// objects parented to bones, vertex groups, animation, drivers.
pub fn rename(doc: &mut Document, arm: Id<Armature>, map: &FxHashMap<String, String>) {
	let new = |n: &str| map.get(n).cloned();
	let swap = |n: &mut String| {
		if let Some(x) = map.get(n) {
			n.clone_from(x);
		}
	};
	let a = doc.armatures.get_mut(arm).unwrap();
	for b in &mut a.bones {
		for n in [&mut b.name, &mut b.parent, &mut b.handle_in, &mut b.handle_out] {
			swap(n);
		}
	}
	swap(&mut a.active_bone);
	let of = users(doc, arm);
	for id in doc.objects.ids() {
		let o = doc.objects.get(id).unwrap();
		let mine = of.contains(&id);
		let has = |c: &Constraint| of.contains(&c.target) || c.params.values().any(|v| points(v, &of));
		let moved = of.contains(&o.parent) && map.contains_key(&o.parent_bone);
		let skin = o.modifiers.iter().any(|m| m.kind == "armature" && m.params.get("object").is_some_and(|v| points(v, &of)));
		if !(mine || moved || skin || o.constraints.iter().chain(o.pose.values().flat_map(|p| &p.constraints)).any(has)) {
			continue;
		}
		let o = doc.objects.get_mut(id).unwrap();
		if moved {
			swap(&mut o.parent_bone);
		}
		if mine {
			o.pose = std::mem::take(&mut o.pose).into_iter().map(|(k, v)| (new(&k).unwrap_or(k), v)).collect();
		}
		for c in o.constraints.iter_mut().chain(o.pose.values_mut().flat_map(|p| &mut p.constraints)) {
			bones_in(c, &of, swap);
		}
		if skin {
			for m in &mut o.modifiers {
				if let Some(Value::Str(g)) = m.params.get_mut("vertex_group") {
					swap(g);
				}
			}
			if let Some(m) = o.data_id::<Mesh>()
				&& doc.meshes.get(m).unwrap().group_names().iter().any(|g| map.contains_key(g))
			{
				rename_groups(doc.meshes.get_mut(m).unwrap(), map);
			}
		}
	}
	// animation: curves in the actions these objects play, and drivers anywhere that read them
	// `objects/Rig/pose/Hand`, and `Rig/pose/Hand` where an object is meant anyway
	let heads: Vec<String> = of.iter().map(|o| doc.path_of((*o).into())).flat_map(|p| [p.strip_prefix("objects/").unwrap_or(&p).to_string(), p.clone()]).collect();
	let own = |p: &mut String| {
		let mut s = split(p);
		if s.len() > 1 && s[0] == "pose"
			&& let Some(n) = new(&s[1])
		{
			s[1] = n;
			*p = join(&s);
		}
	};
	let mut acts: Vec<Id<Action>> = Vec::new();
	for o in &of {
		let x = doc.objects.get(*o).unwrap();
		acts.extend(x.anim.actions());
		if x.anim.drivers.iter().any(|d| d.path.starts_with("pose/")) {
			doc.objects.get_mut(*o).unwrap().anim.drivers.iter_mut().for_each(|d| own(&mut d.path));
		}
	}
	// poses in the library
	acts.extend(doc.actions.iter().filter(|a| a.1.props.contains_key("pose")).map(|a| a.0));
	acts.sort_by_key(|a| a.idx);
	acts.dedup();
	for id in acts {
		if doc.actions.get(id).is_some_and(|a| a.curves.iter().any(|c| split(&c.path).get(1).is_some_and(|b| map.contains_key(b)))) {
			for c in &mut doc.actions.get_mut(id).unwrap().curves {
				own(&mut c.path);
				if let Some(n) = new(&c.group) {
					c.group = n;
				}
			}
		}
	}
	for r in doc.animated() {
		let mut heads = heads.clone();
		if r.id::<Object>().is_some_and(|o| of.contains(&o)) {
			heads.push("self".into());
		}
		let reads = |v: &DriverVar| heads.iter().any(|h| v.path.starts_with(h.as_str()) || v.other.starts_with(h.as_str()));
		if !doc.anim(r).unwrap().drivers.iter().any(|d| d.vars.iter().any(reads)) {
			continue;
		}
		for v in doc.anim_mut(r).unwrap().drivers.iter_mut().flat_map(|d| &mut d.vars) {
			for p in [&mut v.path, &mut v.other] {
				if let Some(rest) = heads.iter().find_map(|h| p.strip_prefix(h.as_str())?.strip_prefix('/')) {
					let mut q = rest.to_string();
					own(&mut q);
					*p = format!("{}/{q}", &p[..p.len() - rest.len() - 1]);
				}
			}
		}
	}
}
pub fn rename_groups(m: &mut Mesh, map: &FxHashMap<String, String>) {
	let all: Vec<String> = m.group_names();
	let name = |n: &str| -> Option<String> {
		let g = n.strip_prefix("group:")?;
		let to = match map.get(g) {
			Some(n) => n.clone(),
			// another group has the name that is given away now
			None if map.iter().any(|(k, v)| v == g && all.contains(k)) => names::unique(g, |n| all.iter().any(|x| x == n) || map.values().any(|x| x == n)),
			None => return None,
		};
		Some(format!("group:{to}"))
	};
	m.attrs = std::mem::take(&mut m.attrs).into_iter().map(|(n, a)| (name(&n).unwrap_or(n), a)).collect();
}

/// Take bones out. Their children go to the nearest bone that stays; with `dissolve` the neighbours fill the gap.
pub fn remove(a: &mut Armature, del: &[usize], dissolve: bool) {
	let names: Vec<String> = del.iter().map(|i| a.bones[*i].name.clone()).collect();
	for n in &names {
		let i = a.bone_index(n).unwrap();
		let b = a.bones[i].clone();
		let kids: Vec<usize> = a.bones.iter().enumerate().filter(|c| c.1.parent == b.name).map(|c| c.0).collect();
		let up = a.bone_index(&b.parent).filter(|_| b.connected);
		if dissolve && let Some(p) = up {
			let h = a.bones[p].head;
			set_ends(&mut a.bones[p], h, b.tail);
		}
		for k in kids {
			let c = &mut a.bones[k];
			c.parent.clone_from(&b.parent);
			if dissolve && c.connected && up.is_none() {
				set_ends(c, b.head, c.tail);
				c.connected = false;
			} else if !dissolve || up.is_none() {
				c.connected = false;
			}
		}
		a.bones.remove(i);
	}
	for b in &mut a.bones {
		for h in [&mut b.handle_in, &mut b.handle_out] {
			if names.contains(h) {
				h.clear();
			}
		}
	}
	if names.contains(&a.active_bone) {
		a.active_bone.clear();
	}
	settle(a);
}
/// Cut a bone into pieces of equal length; returns all of them from head to tail.
pub fn subdivide(a: &mut Armature, i: usize, cuts: usize) -> Vec<usize> {
	let b = a.bones[i].clone();
	let n = cuts + 1;
	let at = |k: usize| b.head.lerp(b.tail, k as f32 / n as f32);
	let mut out = vec![i];
	a.bones[i].tail = at(1);
	let mut last = b.name.clone();
	for k in 1..n {
		let name = free_name(a, &b.name);
		let r = |t: f32| b.head_radius + (b.tail_radius - b.head_radius) * t;
		a.bones.push(Bone { name: name.clone(), parent: last, connected: true, head: at(k), tail: at(k + 1), head_radius: r(k as f32 / n as f32), tail_radius: r((k + 1) as f32 / n as f32), handle_in: String::new(), ..b.clone() });
		out.push(a.bones.len() - 1);
		last = name;
	}
	a.bones[i].tail_radius = b.head_radius + (b.tail_radius - b.head_radius) / n as f32;
	for (k, c) in a.bones.iter_mut().enumerate() {
		if c.parent == b.name && !out.contains(&k) {
			c.parent.clone_from(&last);
		}
	}
	out
}

/// What a constraint has to look like on the other side.
pub fn flip_constraint(c: &mut Constraint, of: &[Id<Object>], known: &dyn Fn(&str) -> bool) {
	bones_in(c, of, |n| {
		let f = names::flip(n);
		if known(&f) {
			*n = f;
		}
	});
	let p = &mut c.params;
	let turn = |p: &mut PropMap, k: &str| {
		if let Some(Value::Float(v)) = p.get_mut(k) {
			*v = -*v;
		}
	};
	match c.kind.as_str() {
		"limit_location" | "limit_rotation" => {
			for x in if c.kind == "limit_location" { &["x"][..] } else { &["y", "z"][..] } {
				let (a, b) = (format!("min_{x}"), format!("max_{x}"));
				turn(p, &a);
				turn(p, &b);
				swap(p, &a, &b);
				swap(p, &format!("use_min_{x}"), &format!("use_max_{x}"));
			}
		}
		"ik" => turn(p, "pole_angle"),
		"child_of" => {
			let m = Mat4::from_scale(FLIP);
			let inv = crate::constraint::matrix_value(p.get("inverse"));
			p.insert("inverse".into(), crate::constraint::value_matrix(m * inv * m));
		}
		"transformation" => {
			for side in ["from", "to"] {
				let what = p.get(&format!("map_{side}")).and_then(Value::as_str).unwrap_or("location").to_string();
				let axes: &[usize] = match what.as_str() {
					"location" => &[0],
					"rotation" => &[1, 2],
					_ => &[],
				};
				let (a, b) = (format!("{side}_min"), format!("{side}_max"));
				let get = |p: &PropMap, k: &str| p.get(k).map(Value::vec3).unwrap_or_default();
				let (mut lo, mut hi) = (get(p, &a), get(p, &b));
				for &i in axes {
					// the ends of the source stay in order, those of the result go with them
					(lo[i], hi[i]) = (-lo[i], -hi[i]);
				}
				p.insert(a, lo.into());
				p.insert(b, hi.into());
			}
		}
		_ => {}
	}
}
fn swap(p: &mut PropMap, a: &str, b: &str) {
	let (x, y) = (p.remove(a), p.remove(b));
	if let Some(x) = x {
		p.insert(b.into(), x);
	}
	if let Some(y) = y {
		p.insert(a.into(), y);
	}
}
/// The mirror image of the channels of a bone.
pub fn flip_pose(p: &mut PoseBone) {
	p.location.x = -p.location.x;
	p.rotation_euler *= -FLIP;
	let q = p.rotation_quaternion;
	p.rotation_quaternion = Quat::from_xyzw(q.x, -q.y, -q.z, q.w);
	(p.rotation_axis_angle.y, p.rotation_axis_angle.z) = (-p.rotation_axis_angle.y, -p.rotation_axis_angle.z);
	(p.bbone_curve_in.x, p.bbone_curve_out.x) = (-p.bbone_curve_in.x, -p.bbone_curve_out.x);
	(p.bbone_roll_in, p.bbone_roll_out) = (-p.bbone_roll_in, -p.bbone_roll_out);
}
/// Make the other side like this one: bones, constraints, drivers. `from`: bones with a side in their name.
pub fn symmetrize(doc: &mut Document, arm: Id<Armature>, from: &[usize]) -> Vec<String> {
	let mut out = Vec::new();
	let src: Vec<Bone> = from.iter().map(|i| doc.armatures.get(arm).unwrap().bones[*i].clone()).filter(|b| names::side_of(&b.name) != 0).collect();
	let a = doc.armatures.get_mut(arm).unwrap();
	for b in &src {
		let mut c = b.clone();
		c.name = names::flip(&b.name);
		(c.parent, c.handle_in, c.handle_out) = (names::flip(&b.parent), names::flip(&b.handle_in), names::flip(&b.handle_out));
		(c.head, c.tail) = (b.head * FLIP, b.tail * FLIP);
		c.roll = roll_to(c.head, c.tail, b.rest().z_axis.truncate() * FLIP).unwrap_or(-b.roll);
		let other = names::flip(&c.collection);
		if a.collections.iter().any(|x| x.name == other) {
			c.collection = other;
		}
		out.push(c.name.clone());
		match a.bone_index(&c.name) {
			Some(i) => a.bones[i] = c,
			None => a.bones.push(c),
		}
	}
	let all: Vec<String> = a.bones.iter().map(|b| b.name.clone()).collect();
	for b in &mut a.bones {
		if !all.contains(&b.parent) {
			b.parent.clear();
		}
	}
	settle(a);
	let known = |n: &str| all.iter().any(|x| x == n);
	let of = users(doc, arm);
	for id in &of {
		let o = doc.objects.get_mut(*id).unwrap();
		for b in &src {
			let Some(mut p) = o.pose.get(&b.name).cloned() else { continue };
			for c in &mut p.constraints {
				flip_constraint(c, &of, &known);
			}
			flip_pose(&mut p);
			(p.ik_min.y, p.ik_max.y) = (-p.ik_max.y, -p.ik_min.y);
			(p.ik_min.z, p.ik_max.z) = (-p.ik_max.z, -p.ik_min.z);
			o.pose.insert(names::flip(&b.name), p);
		}
		// what drives a constraint here drives its image there
		let head = format!("{}/", seg(&o.name));
		let flip_path = |p: &str, o: &Object| {
			let mut s = split(p);
			let k = if p.starts_with("objects/") && p[8..].starts_with(&head) { 2 } else { 0 };
			if s.get(k).is_some_and(|x| x == "pose") && s.len() > k + 1 {
				let f = names::flip(&s[k + 1]);
				if known(&f) {
					s[k + 1] = f;
				}
			} else if s.get(k).is_some_and(|x| x == "props") && s.len() > k + 1 {
				let f = names::flip(&s[k + 1]);
				if o.props.contains_key(&f) {
					s[k + 1] = f;
				}
			}
			join(&s)
		};
		let mut more: Vec<Driver> = Vec::new();
		for d in &o.anim.drivers {
			let s = split(&d.path);
			if s.len() > 2 && s[0] == "pose" && src.iter().any(|b| b.name == s[1]) {
				let mut e = d.clone();
				e.path = flip_path(&d.path, o);
				for v in &mut e.vars {
					(v.path, v.other) = (flip_path(&v.path, o), flip_path(&v.other, o));
				}
				more.push(e);
			}
		}
		o.anim.drivers.retain(|d| !more.iter().any(|m| m.path == d.path));
		o.anim.drivers.extend(more);
	}
	out
}
