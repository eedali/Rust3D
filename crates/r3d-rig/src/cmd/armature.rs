//! Building armatures: bones at rest.
use super::{armature, list3, need_armature, v3};
use crate::bone_edit::{self as be, set_ends};
use crate::names;
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Vec3};
use r3d_core::*;
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};

params! {
	/// One bone, in the space of the armature object.
	BoneSpec {
		/// Name; with `.L` or `.R` at the end it has a side
		name: String,
		/// Parent bone. Empty = a root
		parent: String,
		/// Default: the tail of the parent
		head: Option<[f32; 3]>,
		/// Default: `length` along the parent
		tail: Option<[f32; 3]>,
		/// Used without a tail. Default: as long as the parent
		length: Option<f32>,
		/// Head sits on the tail of the parent. Default: when the two are at the same place
		connected: Option<bool>,
		/// Turn about its own axis in degrees
		roll: Option<f32>,
		/// Direction the Z axis of the bone should point to, instead of `roll`
		z_axis: Option<[f32; 3]>,
		/// Moves the mesh
		deform: bool = true,
		/// More than 1 makes a bendy bone
		segments: i32 = 1,
		/// Bone collection
		collection: String,
	}
	Create {
		/// Name of the object
		name: String = "Armature".into(),
		/// Bones, parents before or after their children. Empty = one bone of length 1
		bones: Vec<BoneSpec>,
		/// Place of the object. Default: the 3D cursor when no bones are given, else the origin
		location: Option<[f32; 3]>,
		/// Also make the bones with a side for the other side
		symmetrize: bool,
	}
	AddBones {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones to add
		bones: Vec<BoneSpec>,
	}
	AddBone {
		/// Armature object. Default: the active one
		armature: String,
		/// Name
		name: String = "Bone".into(),
		/// Parent bone. Empty = a root
		parent: String,
		/// In the space of the armature. Default: the tail of the parent, or the 3D cursor
		head: Option<[f32; 3]>,
		/// Default: one unit up, or along the parent
		tail: Option<[f32; 3]>,
	}
	List {
		/// Armature object. Default: the active one
		armature: String,
		/// Names or patterns. Default: all bones
		bones: Vec<String>,
		/// Give head and tail as posed, in world space, instead of at rest in armature space
		posed: bool,
	}
	Pick {
		/// Armature object. Default: the active one
		armature: String,
		/// Names or patterns (`finger*.L`). Default: the selected bones
		bones: Vec<String>,
	}
	Select {
		/// Armature object. Default: the active one
		armature: String,
		/// Names or patterns. Default: all
		bones: Vec<String>,
		/// set | add | remove | toggle | invert | none
		mode: String = "set".into(),
		/// both | head | tail: in edit mode only one end can be selected
		part: String = "both".into(),
		/// Only bones of this collection
		collection: String,
		/// Make this bone the active one. Default: the last one that gets selected
		active: String,
	}
	Whose {
		/// Armature object. Default: the active one
		armature: String,
	}
	Hierarchy {
		/// Armature object. Default: the active one
		armature: String,
		/// parent | child | linked (whole connected chains) | tree (all below) | more | less | mirror
		to: String = "linked".into(),
		/// Keep the present selection
		extend: bool,
	}
	Similar {
		/// Armature object. Default: the active one
		armature: String,
		/// children | siblings | length | direction | prefix | suffix | collection | parent
		by: String = "length".into(),
		/// How far lengths (as a share) and directions (in half turns) may differ
		threshold: f32 = 0.1,
	}
	TransformBones {
		/// Armature object. Default: the active one
		armature: String,
		/// Whole bones by name. Default: the selected bones, heads and tails
		bones: Vec<String>,
		#[serde(flatten)]
		delta: Delta,
		/// median | individual | cursor | active. Default: the pivot setting of the scene
		pivot: String,
		/// Move the bones of the other side too. Default: the X mirror setting of the scene
		mirror: Option<bool>,
	}
	Extrude {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones to go on from their tails. Default: the selected tails and heads
		bones: Vec<String>,
		/// From the end to the new tail, in world space. Default: on in the direction of the bone, as long as it is
		offset: Option<[f32; 3]>,
		/// Make a pair, left and right. Default: the X mirror setting of the scene
		mirror: Option<bool>,
		/// How many bones in a row
		#[schemars(range(max = 1000))]
		count: i32 = 1,
	}
	Subdivide {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Number of cuts
		cuts: i32 = 1,
	}
	Parent {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones that get a parent. Default: the selected ones
		bones: Vec<String>,
		/// The parent. Default: the active bone
		parent: String,
		/// Move the bones so that their heads sit on the parent's tail
		connected: bool,
	}
	Unparent {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Keep the parent, only let go of its tail
		disconnect_only: bool,
	}
	Roll {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Where the Z axis should point: x | -x | y | -y | z | -z (axes of the armature) | active (like the active bone) | cursor | tangent_z | tangent_x (Z, or X, away from the bend of the chain) | vector | angle
		to: String = "z".into(),
		/// For `vector`: a direction in the space of the armature
		vector: [f32; 3],
		/// For `angle`: roll in degrees
		angle: f32,
		/// With `angle`: turn by it, not to it
		relative: bool,
		/// The other way round
		flip: bool,
		/// Least turn: any of the four side axes may do
		shortest: bool,
	}
	Fill {
		/// Armature object. Default: the active one
		armature: String,
		/// Name of the new bone
		name: String,
	}
	Delete {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
	}
	Duplicate {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Move the copies by this, in world space
		offset: [f32; 3],
	}
	Symmetrize {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones with a side in their name. Default: the selected ones, or all of one side
		bones: Vec<String>,
		/// auto | left_to_right | right_to_left. auto takes the side the bones are on
		direction: String = "auto".into(),
	}
	Rename {
		/// Armature object. Default: the active one
		armature: String,
		/// Bone
		bone: String,
		/// New name; vertex groups, animation, constraints and drivers follow
		name: String,
	}
	Names {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Text to look for
		find: String,
		/// Text to put in its place
		replace: String,
		/// Text in front
		prefix: String,
		/// Text at the end
		suffix: String,
		/// Give a side by the place: x | y | z. Left is +X
		side: String,
	}
	SetBones {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Moves the mesh
		deform: Option<bool>,
		/// Turns with its parent
		inherit_rotation: Option<bool>,
		/// full | none | average | aligned | fix_shear
		inherit_scale: Option<String>,
		/// Its location is counted along its own axes
		local_location: Option<bool>,
		/// Pieces of a bendy bone; 1 = a stiff bone
		segments: Option<i32>,
		/// Bone that shapes the start of a bendy bone
		handle_in: Option<String>,
		/// Bone that shapes the end of a bendy bone
		handle_out: Option<String>,
		/// Reach of the envelope beyond the radii
		envelope_distance: Option<f32>,
		/// Strength of the envelope
		envelope_weight: Option<f32>,
		/// Radius of the envelope at the head
		head_radius: Option<f32>,
		/// Radius of the envelope at the tail
		tail_radius: Option<f32>,
		/// Multiply reach and radii of the envelope
		scale_envelope: Option<f32>,
		/// Length; the tail moves
		length: Option<f32>,
		/// Place of the head in the space of the armature. The tail of a parent it is connected to comes along
		head: Option<[f32; 3]>,
		/// Place of the tail in the space of the armature
		tail: Option<[f32; 3]>,
		/// Roll in degrees
		roll: Option<f32>,
	}
	Hide {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Hide all others
		unselected: bool,
	}
	Collect {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones that go into the collection. Default: the selected ones
		bones: Vec<String>,
		/// Collection; made when it does not exist. Empty = into none
		collection: String,
	}
	SetCollection {
		/// Armature object. Default: the active one
		armature: String,
		/// Collection
		collection: String,
		/// New name
		name: String,
		/// Hide its bones
		hidden: Option<bool>,
		/// Colour of its bones
		color: Option<[f32; 3]>,
		/// Show only this one
		solo: bool,
		/// Take it away; its bones stay
		remove: bool,
	}
	Join {
		/// Armature objects to put into the active one. Default: the selected ones
		objects: Vec<String>,
	}
	Separate {
		/// Armature object. Default: the active one
		armature: String,
		/// Bones. Default: the selected ones
		bones: Vec<String>,
		/// Name of the new object
		name: String,
	}
}

/// Bones a command works on: named ones, else the selection of the present mode.
pub fn picked(s: &Session, o: Id<Object>, arm: Id<Armature>, names: &[String]) -> Result<Vec<usize>> {
	let a = s.doc.armatures.get(arm).unwrap();
	if !names.is_empty() {
		let all: Vec<String> = a.bones.iter().map(|b| b.name.clone()).collect();
		return Ok(crate::keys::pick_names(&all, names)?.iter().map(|n| a.bone_index(n).unwrap()).collect());
	}
	let x = s.doc.objects.get(o).unwrap();
	let l: Vec<usize> = (0..a.bones.len()).filter(|i| { let b = &a.bones[*i]; !b.hidden && if s.mode == Mode::Pose { x.pose.get(&b.name).is_some_and(|p| p.selected) } else { b.selected } }).collect();
	if l.is_empty() {
		bail!("no bone is selected; name some with `bones`");
	}
	Ok(l)
}
fn active(a: &Armature) -> Result<usize> {
	a.bone_index(&a.active_bone).ok_or_else(|| anyhow!("there is no active bone; name one"))
}
/// Select exactly these ends.
fn select_ends(a: &mut Armature, on: &[(usize, bool, bool)]) {
	for b in &mut a.bones {
		(b.selected, b.select_head, b.select_tail) = (false, false, false);
	}
	for &(i, h, t) in on {
		let b = &mut a.bones[i];
		(b.selected, b.select_head, b.select_tail) = (h && t, h, t);
	}
	if let Some(l) = on.last() {
		a.active_bone = a.bones[l.0].name.clone();
	}
}
fn whole(l: &[usize]) -> Vec<(usize, bool, bool)> {
	l.iter().map(|i| (*i, true, true)).collect()
}
fn names_of(a: &Armature, l: &[usize]) -> Vec<String> {
	l.iter().map(|i| a.bones[*i].name.clone()).collect()
}

/// Turn a list of descriptions into bones; the order does not matter.
pub fn build(a: &mut Armature, list: &[BoneSpec]) -> Result<Vec<usize>> {
	let mut left: Vec<&BoneSpec> = list.iter().collect();
	let mut out = Vec::new();
	while !left.is_empty() {
		let n = left.len();
		let mut wait = Vec::new();
		for x in left {
			if a.bone(&x.parent).is_none() && !x.parent.is_empty() {
				if !list.iter().any(|y| y.name == x.parent) {
					bail!("bone '{}' wants the parent '{}', which does not exist", x.name, x.parent);
				}
				wait.push(x);
				continue;
			}
			out.push(push(a, x)?);
		}
		if wait.len() == n {
			bail!("the bones {} are each other's parents", wait.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "));
		}
		left = wait;
	}
	be::settle(a);
	Ok(out)
}
fn push(a: &mut Armature, x: &BoneSpec) -> Result<usize> {
	let up = a.bone(&x.parent).cloned();
	let head = x.head.map(v3).or(up.as_ref().map(|p| p.tail)).unwrap_or_default();
	let dir = up.as_ref().map_or(Vec3::Z, |p| (p.tail - p.head).normalize_or(Vec3::Z));
	let len = x.length.or(up.as_ref().map(|p| p.length())).unwrap_or(1.0);
	let tail = x.tail.map_or(head + dir * len, v3);
	if tail.distance(head) < 1e-6 {
		bail!("bone '{}' has no length: head and tail are both at {head}", x.name);
	}
	let connected = up.as_ref().is_some_and(|p| x.connected.unwrap_or(p.tail.distance(head) < 1e-5));
	let head = if connected { up.as_ref().unwrap().tail } else { head };
	if !x.name.is_empty() && a.bone(&x.name).is_some() {
		bail!("there are two bones called '{}'", x.name);
	}
	let name = be::free_name(a, if x.name.is_empty() { "Bone" } else { &x.name });
	let len = head.distance(tail);
	let mut b = Bone { name, parent: x.parent.clone(), connected, head, tail, deform: x.deform, segments: x.segments.clamp(1, 32), collection: x.collection.clone(), head_radius: len * 0.1, tail_radius: len * 0.1, envelope_distance: len * 0.25, ..Default::default() };
	if let Some(r) = x.roll {
		b.roll = r.to_radians();
	}
	if let Some(z) = x.z_axis {
		b.roll = be::roll_to(head, tail, v3(z)).unwrap_or(0.0);
	}
	if !x.collection.is_empty() && !a.collections.iter().any(|c| c.name == x.collection) {
		a.collections.push(BoneCollection { name: x.collection.clone(), ..Default::default() });
	}
	a.bones.push(b);
	Ok(a.bones.len() - 1)
}

fn world_of(s: &Session, o: Id<Object>) -> Mat4 {
	r3d_eval::World::new(&s.doc).matrix(o)
}
/// From the world into the space of the bones.
pub fn into_bones(s: &Session, o: Id<Object>) -> Result<Mat4> {
	let m = world_of(s, o).inverse();
	if !m.is_finite() {
		bail!("{} is scaled to nothing; give it a scale other than 0 first", s.doc.objects.get(o).map_or("the armature", |x| &x.name));
	}
	Ok(m)
}
fn mirror_on(s: &Session, m: Option<bool>) -> bool {
	m.unwrap_or(s.doc.active_scene().tools.mirror_x)
}
pub fn pivot_name(s: &Session, p: &str) -> String {
	if p.is_empty() { s.doc.active_scene().tools.pivot.clone() } else { p.into() }
}

fn transform(s: &mut Session, a: TransformBones) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let (w, back) = (world_of(s, o), into_bones(s, o)?);
	let cursor = s.doc.active_scene().cursor.location;
	let mirror = mirror_on(s, a.mirror);
	let named = if a.bones.is_empty() { None } else { Some(picked(s, o, arm, &a.bones)?) };
	let x = s.doc.armatures.get(arm).unwrap();
	let n = x.bones.len();
	let (h, t) = be::joints(x);
	let on = match &named {
		Some(l) => {
			let mut on = vec![false; 2 * n];
			for &i in l {
				(on[h[i]], on[t[i]]) = (true, true);
			}
			on
		}
		None => be::selected_joints(x),
	};
	let l: Vec<usize> = (0..2 * n).filter(|j| on[*j]).collect();
	if l.is_empty() {
		bail!("no bone is selected; name some with `bones`");
	}
	let at = |j: usize| w.transform_point3(be::joint_at(x, j));
	// where joints end up
	let mut to: Vec<Vec3> = (0..2 * n).map(at).collect();
	let mut mat = vec![Mat4::IDENTITY; 2 * n];
	let pivot = pivot_name(s, &a.pivot);
	match pivot.as_str() {
		"individual" => {
			// connected bones that are selected together turn as one, about the head of the first
			let full: Vec<bool> = (0..n).map(|i| on[h[i]] && on[t[i]]).collect();
			for i in 0..n {
				let mut root = i;
				while full[root] && x.bones[root].connected {
					match x.bone_index(&x.bones[root].parent) {
						Some(p) if full[p] => root = p,
						_ => break,
					}
				}
				let m = a.delta.matrix(at(h[root]));
				if on[h[i]] {
					mat[h[i]] = m;
				}
				if on[t[i]] {
					mat[t[i]] = m;
				}
			}
		}
		p => {
			let c = match p {
				"cursor" => cursor,
				"active" => match x.bone_index(&x.active_bone) {
					Some(i) => at(h[i]),
					None => bail!("there is no active bone to turn about"),
				},
				"bounds" => {
					let (lo, hi) = l.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), j| (a.min(at(*j)), b.max(at(*j))));
					(lo + hi) * 0.5
				}
				_ => l.iter().map(|j| at(*j)).sum::<Vec3>() / l.len() as f32,
			};
			let m = a.delta.matrix(c);
			l.iter().for_each(|j| mat[*j] = m);
		}
	}
	l.iter().for_each(|j| to[*j] = mat[*j].transform_point3(to[*j]));
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let mut changed = Vec::new();
	for i in 0..n {
		let b = &mut x.bones[i];
		match (on[h[i]], on[t[i]]) {
			(false, false) => continue,
			(true, true) if mat[h[i]] == mat[t[i]] => be::transform(b, back * mat[h[i]] * w),
			_ => set_ends(b, back.transform_point3(to[h[i]]), back.transform_point3(to[t[i]])),
		}
		changed.push(i);
	}
	if mirror {
		be::mirror_edit(x, &changed);
	}
	be::settle(x);
	Ok(json!({ "bones": changed.len() }))
}

fn extrude(s: &mut Session, a: Extrude) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let back = into_bones(s, o)?;
	let off = a.offset.map(|d| back.transform_vector3(v3(d)));
	let mirror = mirror_on(s, a.mirror);
	let x = s.doc.armatures.get(arm).unwrap();
	let n = x.bones.len();
	let (heads, _) = be::joints(x);
	let mut from: Vec<usize> = if a.bones.is_empty() { be::selected_joints(x).iter().enumerate().filter(|j| *j.1).map(|j| j.0).collect() } else { picked(s, o, arm, &a.bones)? };
	// of a whole bone only the tail goes on
	from.retain(|j| *j < n || !from_whole(x, *j - n, &heads));
	if from.is_empty() {
		bail!("select the tail or the head of a bone first");
	}
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let mut ends = Vec::new();
	let mut names = Vec::new();
	for j in from {
		let at = be::joint_at(x, j);
		let src = x.bones[if j < n { j } else { j - n }].clone();
		// the pair of a bone that has one is made from its own tail
		let sides: &[i32] = if mirror && names::side_of(&src.name) == 0 && off.is_none_or(|d| d.x.abs() > 1e-6) { &[1, -1] } else { &[0] };
		for side in sides {
			let mut d = off.unwrap_or(if j < n { src.tail - src.head } else { src.head - src.tail });
			if *side != 0 {
				d.x = d.x.abs() * *side as f32;
			} else if mirror && names::side_of(&src.name) != 0 && x.bone(&names::flip(&src.name)).is_some() && a.offset.is_some() && at.x < 0.0 && d.x > 0.0 && !a.bones.is_empty() {
				// both sides were named: each goes outwards
				d.x = -d.x;
			}
			let (mut head, mut parent, mut joined) = (at, if j < n { src.name.clone() } else { String::new() }, j < n);
			for _ in 0..a.count.clamp(1, 1000) {
				let name = be::free_name(x, &names::with_side(&src.name, *side));
				let tail = if d.length() > 1e-6 { head + d } else { head + (src.tail - src.head).normalize_or(Vec3::Z) * 1e-4 };
				let mut b = Bone { name: name.clone(), parent, connected: joined, head: src.head, tail: src.tail, selected: false, select_head: false, select_tail: false, handle_in: String::new(), handle_out: String::new(), ..src.clone() };
				set_ends(&mut b, head, tail);
				x.bones.push(b);
				names.push(name.clone());
				(head, parent, joined) = (tail, name, true);
			}
			ends.push((x.bones.len() - 1, false, true));
		}
	}
	select_ends(x, &ends);
	Ok(json!({ "bones": names }))
}
fn from_whole(a: &Armature, i: usize, heads: &[usize]) -> bool {
	let on = be::selected_joints(a);
	on[heads[i]] && on[i]
}

/// Direction in which a chain bends at a bone, away from the middle of its neighbours.
fn bend(a: &Armature, i: usize) -> Option<Vec3> {
	let b = &a.bones[i];
	let d = (b.tail - b.head).normalize_or(Vec3::Y);
	let up = a.bone(&b.parent).filter(|_| b.connected).map(|p| (b.head - p.head).normalize_or(d));
	let down = a.bones.iter().find(|c| c.parent == b.name && c.connected).map(|c| (c.tail - b.tail).normalize_or(d));
	let v = down.unwrap_or(d) - up.unwrap_or(d);
	// the chain turns towards v; Z looks the other way
	let v = -(v - d * d.dot(v));
	(v.length() > 1e-4).then(|| v.normalize())
}
fn roll(s: &mut Session, a: Roll) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let l = picked(s, o, arm, &a.bones)?;
	let cursor = into_bones(s, o)?.transform_point3(s.doc.active_scene().cursor.location);
	let mirror = s.doc.active_scene().tools.mirror_x;
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let like = if a.to == "active" { Some(x.bones[active(x)?].rest().z_axis.truncate()) } else { None };
	let mut n = 0;
	for &i in &l {
		let b = &x.bones[i];
		if a.to == "angle" {
			let r = a.angle.to_radians();
			x.bones[i].roll = if a.relative { b.roll + r } else { r };
			n += 1;
			continue;
		}
		let mut z = match a.to.as_str() {
			"active" => like.unwrap(),
			"cursor" => cursor - b.head,
			"tangent_z" | "tangent_x" => match bend(x, i) {
				Some(v) if a.to == "tangent_z" => v,
				Some(v) => v.cross((b.tail - b.head).normalize_or(Vec3::Y)),
				None => continue,
			},
			"vector" => v3(a.vector),
			t => {
				let (k, sign) = crate::constraint::axis(t);
				if !matches!(t, "x" | "y" | "z" | "-x" | "-y" | "-z") {
					bail!("to: '{t}' is not one of x, -x, y, -y, z, -z, active, cursor, tangent_z, tangent_x, vector, angle");
				}
				Vec3::AXES[k] * sign
			}
		};
		if a.flip {
			z = -z;
		}
		if a.shortest {
			// whichever side axis is nearest gives way
			let m = b.rest();
			let mz = m.z_axis.truncate();
			let y = m.y_axis.truncate();
			z = [z, -z, z.cross(y), y.cross(z)].into_iter().max_by(|p, q| p.normalize_or_zero().dot(mz).total_cmp(&q.normalize_or_zero().dot(mz))).unwrap();
		}
		if let Some(r) = be::roll_to(b.head, b.tail, z) {
			x.bones[i].roll = r;
			n += 1;
		}
	}
	if mirror {
		be::mirror_edit(x, &l);
	}
	Ok(json!({ "bones": n }))
}

fn select(s: &mut Session, a: Select) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let x = s.doc.armatures.get(arm).unwrap();
	let all: Vec<String> = x.bones.iter().map(|b| b.name.clone()).collect();
	let named = if a.bones.is_empty() { all.clone() } else { crate::keys::pick_names(&all, &a.bones)? };
	if !a.collection.is_empty() && !x.collections.iter().any(|c| c.name == a.collection) {
		bail!("no bone collection '{}'", a.collection);
	}
	let hit: Vec<bool> = x.bones.iter().map(|b| named.contains(&b.name) && (a.collection.is_empty() || b.collection == a.collection)).collect();
	let (ph, pt) = match a.part.as_str() {
		"both" => (true, true),
		"head" => (true, false),
		"tail" => (false, true),
		p => bail!("part: '{p}' is not one of both, head, tail"),
	};
	let f = |old: bool, hit: bool| -> Result<bool> {
		Ok(match a.mode.as_str() {
			"set" => hit,
			"add" => old || hit,
			"remove" => old && !hit,
			"toggle" => old != hit,
			"invert" => !old,
			"none" => false,
			m => bail!("mode: '{m}' is not one of set, add, remove, toggle, invert, none"),
		})
	};
	let hidden = |b: &Bone| b.hidden || x.collections.iter().any(|c| c.hidden && c.name == b.collection);
	let show: Vec<bool> = x.bones.iter().map(|b| !hidden(b)).collect();
	let mut last = a.active.clone();
	if s.mode != Mode::Pose {
		let x = s.doc.armatures.get_mut(arm).unwrap();
		for (i, b) in x.bones.iter_mut().enumerate() {
			(b.select_head, b.select_tail) = (show[i] && f(b.select_head || b.selected, hit[i] && ph)?, show[i] && f(b.select_tail || b.selected, hit[i] && pt)?);
			b.selected = b.select_head && b.select_tail;
			if a.active.is_empty() && hit[i] && (b.select_head || b.select_tail) {
				last.clone_from(&b.name);
			}
		}
	}
	if s.mode != Mode::Edit {
		let x = s.doc.objects.get_mut(o).unwrap();
		for (i, n) in all.iter().enumerate() {
			let old = x.pose.get(n).is_some_and(|p| p.selected);
			let new = show[i] && f(old, hit[i])?;
			if new != old {
				x.pose.entry(n.clone()).or_default().selected = new;
			}
			if a.active.is_empty() && hit[i] && new {
				last.clone_from(n);
			}
		}
	}
	if !last.is_empty() {
		if !all.contains(&last) {
			bail!("no bone '{last}'");
		}
		s.doc.armatures.get_mut(arm).unwrap().active_bone = last;
	}
	selection(s, o, arm)
}
fn selection(s: &Session, o: Id<Object>, arm: Id<Armature>) -> Result<Json> {
	let l = picked(s, o, arm, &[]).unwrap_or_default();
	Ok(json!({ "selected": names_of(s.doc.armatures.get(arm).unwrap(), &l) }))
}
/// Select exactly these bones, in the present mode.
fn choose(s: &mut Session, o: Id<Object>, arm: Id<Armature>, l: &[usize], extend: bool) -> Result<Json> {
	let bones = names_of(s.doc.armatures.get(arm).unwrap(), l);
	let name = s.doc.objects.get(o).unwrap().name.clone();
	if bones.is_empty() {
		if !extend {
			select(s, Select { armature: name, mode: "none".into(), ..Default::default() })?;
		}
		return selection(s, o, arm);
	}
	let bones = bones.iter().map(|b| b.replace('*', "?")).collect();
	select(s, Select { armature: name, bones, mode: if extend { "add" } else { "set" }.into(), ..Default::default() })
}
fn hierarchy(s: &mut Session, a: Hierarchy) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let l = picked(s, o, arm, &[])?;
	let x = s.doc.armatures.get(arm).unwrap();
	let rig = &super::rig(s, arm)?;
	let n = x.bones.len();
	let up = |i: usize| (rig.parent[i] != crate::bones::NONE).then(|| rig.parent[i] as usize);
	let kids = |i: usize| (0..n).filter(move |k| rig.parent[*k] == i as u32);
	let mut on = vec![false; n];
	l.iter().for_each(|i| on[*i] = true);
	let old = on.clone();
	match a.to.as_str() {
		"parent" => {
			on = vec![false; n];
			l.iter().for_each(|i| on[up(*i).unwrap_or(*i)] = true);
		}
		"child" => {
			on = vec![false; n];
			for i in &l {
				// the connected child, else all of them
				let k: Vec<usize> = kids(*i).collect();
				let c: Vec<usize> = k.iter().copied().filter(|k| x.bones[*k].connected).collect();
				let k = if c.is_empty() { k } else { c };
				if k.is_empty() {
					on[*i] = true;
				}
				k.iter().for_each(|k| on[*k] = true);
			}
		}
		"linked" | "tree" | "more" | "less" => loop {
			let before = on.clone();
			for i in 0..n {
				match a.to.as_str() {
					"linked" if x.bones[i].connected => {
						if let Some(p) = up(i) {
							let v = on[i] || on[p];
							(on[i], on[p]) = (v, v);
						}
					}
					"tree" => on[i] |= up(i).is_some_and(|p| on[p]),
					"more" => on[i] |= up(i).is_some_and(|p| before[p]) || kids(i).any(|k| before[k]),
					"less" => on[i] &= !(up(i).is_some_and(|p| !before[p]) || kids(i).any(|k| !before[k])),
					_ => {}
				}
			}
			if on == before || matches!(a.to.as_str(), "more" | "less") {
				break;
			}
		},
		"mirror" => {
			on = vec![false; n];
			l.iter().for_each(|i| on[x.bone_index(&names::flip(&x.bones[*i].name)).unwrap_or(*i)] = true);
		}
		t => bail!("to: '{t}' is not one of parent, child, linked, tree, more, less, mirror"),
	}
	let l: Vec<usize> = (0..n).filter(|i| on[*i] || a.extend && old[*i]).collect();
	choose(s, o, arm, &l, false)
}
fn similar(s: &mut Session, a: Similar) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let x = s.doc.armatures.get(arm).unwrap();
	let k = active(x)?;
	let b = &x.bones[k];
	let part = |n: &str, last: bool| {
		let sep = ['.', '_', '-', ' '];
		if last { n.rfind(sep).map(|i| n[i..].to_string()) } else { n.find(sep).map(|i| n[..=i].to_string()) }
	};
	let rig = super::rig(s, arm)?;
	let below = |mut i: usize| loop {
		if rig.parent[i] == crate::bones::NONE {
			break false;
		}
		i = rig.parent[i] as usize;
		if i == k {
			break true;
		}
	};
	let dir = |b: &Bone| (b.tail - b.head).normalize_or(Vec3::Y);
	if !matches!(a.by.as_str(), "children" | "siblings" | "length" | "direction" | "prefix" | "suffix" | "collection" | "parent") {
		bail!("by: '{}' is not one of children, siblings, length, direction, prefix, suffix, collection, parent", a.by);
	}
	let l: Vec<usize> = (0..x.bones.len())
		.filter(|i| {
			let c = &x.bones[*i];
			*i == k
				|| match a.by.as_str() {
					"children" => below(*i),
					"siblings" | "parent" => c.parent == b.parent,
					"length" => (c.length() - b.length()).abs() <= a.threshold * b.length(),
					"direction" => dir(c).angle_between(dir(b)) <= a.threshold * std::f32::consts::PI,
					"prefix" => part(&b.name, false).is_some_and(|p| c.name.starts_with(&p)),
					"suffix" => part(&b.name, true).is_some_and(|p| c.name.ends_with(&p)),
					_ => c.collection == b.collection,
				}
		})
		.collect();
	let keep = x.active_bone.clone();
	let r = choose(s, o, arm, &l, false)?;
	s.doc.armatures.get_mut(arm).unwrap().active_bone = keep;
	Ok(r)
}

fn fill(s: &mut Session, a: Fill) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let cursor = into_bones(s, o)?.transform_point3(s.doc.active_scene().cursor.location);
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let n = x.bones.len();
	let l: Vec<usize> = be::selected_joints(x).iter().enumerate().filter(|j| *j.1).map(|j| j.0).collect();
	let b = match l[..] {
		// from the joint to the cursor
		[j] => {
			let parent = if j < n { x.bones[j].name.clone() } else { String::new() };
			Bone { connected: !parent.is_empty(), parent, head: be::joint_at(x, j), tail: cursor, ..Default::default() }
		}
		[p, q] => {
			// from a tail to a head when there is the choice, else to the one nearer to the cursor
			let (p, q) = match (p < n, q < n) {
				(false, true) => (q, p),
				(a, b) if a == b && be::joint_at(x, p).distance(cursor) < be::joint_at(x, q).distance(cursor) => (q, p),
				_ => (p, q),
			};
			let parent = if p < n { x.bones[p].name.clone() } else { String::new() };
			Bone { connected: !parent.is_empty(), parent, head: be::joint_at(x, p), tail: be::joint_at(x, q), ..Default::default() }
		}
		_ => bail!("select one or two joints to put a bone between; there are {} selected", l.len()),
	};
	if b.length() < 1e-6 {
		bail!("the two ends are at the same place");
	}
	let name = be::free_name(x, if a.name.is_empty() { "Bone" } else { &a.name });
	let len = b.length();
	x.bones.push(Bone { name: name.clone(), head_radius: len * 0.1, tail_radius: len * 0.1, envelope_distance: len * 0.25, ..b });
	if let [p, q] = l[..] {
		// a bone that begins where the new one ends hangs on it from now on
		for j in [p, q].into_iter().filter(|j| *j >= n) {
			let c = &mut x.bones[j - n];
			if c.parent.is_empty() && c.head.distance(x.bones[n].tail) < 1e-5 {
				let new = x.bones[n].name.clone();
				let c = &mut x.bones[j - n];
				(c.parent, c.connected) = (new, true);
			}
		}
	}
	select_ends(x, &[(n, false, true)]);
	Ok(json!({ "bone": name }))
}

/// Drop what poses keep for bones that are gone.
fn prune(s: &mut Session, arm: Id<Armature>) {
	let of = be::users(&s.doc, arm);
	let a = s.doc.armatures.get(arm).unwrap();
	let have: std::collections::HashSet<String> = a.bones.iter().map(|b| b.name.clone()).collect();
	for o in of {
		if s.doc.objects.get(o).unwrap().pose.keys().any(|k| !have.contains(k)) {
			s.doc.objects.get_mut(o).unwrap().pose.retain(|k, _| have.contains(k));
		}
	}
}
fn delete(s: &mut Session, a: Delete, dissolve: bool) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let l = picked(s, o, arm, &a.bones)?;
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let names = names_of(x, &l);
	be::remove(x, &l, dissolve);
	prune(s, arm);
	Ok(json!({ "bones": names }))
}
fn duplicate(s: &mut Session, a: Duplicate) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let l = picked(s, o, arm, &a.bones)?;
	let off = into_bones(s, o)?.transform_vector3(v3(a.offset));
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let mut map: FxHashMap<String, String> = FxHashMap::default();
	let mut new = Vec::new();
	for &i in &l {
		let mut b = x.bones[i].clone();
		let name = be::free_name(x, &b.name);
		map.insert(std::mem::replace(&mut b.name, name.clone()), name);
		(b.head, b.tail) = (b.head + off, b.tail + off);
		x.bones.push(b);
		new.push(x.bones.len() - 1);
	}
	for &i in &new {
		let b = &mut x.bones[i];
		match map.get(&b.parent) {
			Some(p) => b.parent.clone_from(p),
			None => b.connected = false,
		}
		for h in [&mut b.handle_in, &mut b.handle_out] {
			if let Some(p) = map.get(h) {
				h.clone_from(p);
			}
		}
	}
	select_ends(x, &whole(&new));
	let names = names_of(x, &new);
	for id in be::users(&s.doc, arm) {
		let of = [id];
		let x = s.doc.objects.get_mut(id).unwrap();
		for (old, name) in &map {
			let Some(mut p) = x.pose.get(old).cloned() else { continue };
			for c in &mut p.constraints {
				be::bones_in(c, &of, |n| if let Some(m) = map.get(n) { n.clone_from(m) });
			}
			x.pose.insert(name.clone(), p);
		}
	}
	Ok(json!({ "bones": names }))
}
fn symmetrize(s: &mut Session, a: Symmetrize) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let x = s.doc.armatures.get(arm).unwrap();
	let l = match picked(s, o, arm, &a.bones) {
		Err(_) if a.bones.is_empty() => (0..x.bones.len()).collect(),
		r => r?,
	};
	let mut l: Vec<usize> = l.into_iter().filter(|i| names::side_of(&x.bones[*i].name) != 0).collect();
	let count = |k: i32| l.iter().filter(|i| names::side_of(&x.bones[**i].name) == k).count();
	let side = match a.direction.as_str() {
		"left_to_right" => 1,
		"right_to_left" => -1,
		"auto" => match (count(1), count(-1)) {
			(_, 0) => 1,
			(0, _) => -1,
			// both: the side of the active bone
			_ => match names::side_of(&x.active_bone) {
				0 => 1,
				k => k,
			},
		},
		d => bail!("direction: '{d}' is not one of auto, left_to_right, right_to_left"),
	};
	l.retain(|i| names::side_of(&x.bones[*i].name) == side);
	if l.is_empty() {
		bail!("none of the bones has a side in its name; end them with .L or .R (bone.names with side: x does it)");
	}
	let out = be::symmetrize(&mut s.doc, arm, &l);
	Ok(json!({ "bones": out }))
}
fn rename_with(s: &mut Session, arm: Id<Armature>, l: &[(usize, String)]) -> Result<Json> {
	let x = s.doc.armatures.get(arm).unwrap();
	let mut taken: Vec<String> = x.bones.iter().enumerate().filter(|b| !l.iter().any(|y| y.0 == b.0)).map(|b| b.1.name.clone()).collect();
	let mut map = FxHashMap::default();
	let mut out = Vec::new();
	for (i, n) in l {
		if n.trim().is_empty() {
			bail!("a bone needs a name");
		}
		let n = names::unique(n, |n| taken.iter().any(|t| t == n));
		taken.push(n.clone());
		out.push(n.clone());
		if x.bones[*i].name != n {
			map.insert(x.bones[*i].name.clone(), n);
		}
	}
	be::rename(&mut s.doc, arm, &map);
	Ok(json!({ "bones": out, "renamed": map.len() }))
}
fn join(s: &mut Session, a: Join) -> Result<Json> {
	let into = s.active()?;
	let (into, arm) = armature(s, &s.doc.objects.get(into).unwrap().name.clone())?;
	let l: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|o| *o != into && s.doc.objects.get(*o).unwrap().data_id::<Armature>().is_some()).collect();
	if l.is_empty() {
		bail!("select other armatures too, or name them with `objects`");
	}
	let world = r3d_eval::World::new(&s.doc);
	let base = world.matrix(into);
	let mut n = 0;
	for o in l {
		let m = base.inverse() * world.matrix(o);
		let mut from = s.doc.objects.get(o).unwrap().data_id::<Armature>().unwrap();
		if be::users(&s.doc, from).len() > 1 {
			// others keep the old one
			let c = s.doc.armatures.get(from).unwrap().clone();
			from = s.doc.armatures.add(c);
			s.doc.objects.get_mut(o).unwrap().data = Some(from.into());
		}
		let have = s.doc.armatures.get(arm).unwrap().clone();
		let mut map = FxHashMap::default();
		for b in &s.doc.armatures.get(from).unwrap().bones {
			let name = names::unique(&b.name, |n| have.bone(n).is_some() || map.values().any(|x: &String| x == n));
			if name != b.name {
				map.insert(b.name.clone(), name);
			}
		}
		be::rename(&mut s.doc, from, &map);
		let src = s.doc.armatures.get(from).unwrap().clone();
		let x = s.doc.armatures.get_mut(arm).unwrap();
		for mut b in src.bones {
			be::transform(&mut b, m);
			x.bones.push(b);
			n += 1;
		}
		for c in src.collections {
			if !x.collections.iter().any(|y| y.name == c.name) {
				x.collections.push(c);
			}
		}
		// everything that pointed at the old object
		let pose = std::mem::take(&mut s.doc.objects.get_mut(o).unwrap().pose);
		s.doc.objects.get_mut(into).unwrap().pose.extend(pose);
		let (old, new) = (DataRef::from(o), DataRef::from(into));
		for id in s.doc.objects.ids() {
			let c = s.doc.objects.get(id).unwrap();
			let refs = |p: &PropMap| p.values().any(|v| v.as_ref() == Some(old));
			let cons = || c.constraints.iter().chain(c.pose.values().flat_map(|p| &p.constraints));
			if c.parent != o && !c.modifiers.iter().any(|m| refs(&m.params)) && !cons().any(|c| c.target == o || refs(&c.params)) {
				continue;
			}
			let c = s.doc.objects.get_mut(id).unwrap();
			if c.parent == o {
				c.parent = into;
				if c.parent_bone.is_empty() {
					c.parent_inverse = m * c.parent_inverse;
				}
			}
			for t in c.constraints.iter_mut().chain(c.pose.values_mut().flat_map(|p| &mut p.constraints)) {
				if t.target == o {
					t.target = into;
				}
			}
			let maps = c.modifiers.iter_mut().map(|m| &mut m.params).chain(c.constraints.iter_mut().map(|c| &mut c.params)).collect::<Vec<_>>();
			let mut all = maps;
			all.extend(c.pose.values_mut().flat_map(|p| &mut p.constraints).map(|c| &mut c.params));
			for v in all.into_iter().flat_map(|p| p.values_mut()).filter(|v| v.as_ref() == Some(old)) {
				*v = Value::Ref(new);
			}
		}
		s.doc.delete_object(o);
	}
	Ok(json!({ "bones": n }))
}
fn separate(s: &mut Session, a: Separate) -> Result<Json> {
	let (o, arm) = armature(s, &a.armature)?;
	let l = picked(s, o, arm, &a.bones)?;
	let names = names_of(s.doc.armatures.get(arm).unwrap(), &l);
	let x = s.doc.armatures.get_mut(arm).unwrap();
	if l.len() == x.bones.len() {
		bail!("these are all the bones; nothing would be left");
	}
	let mut new = Armature { name: x.name.clone(), collections: x.collections.clone(), display: x.display.clone(), ..Default::default() };
	new.bones = l.iter().map(|i| x.bones[*i].clone()).collect();
	for b in &mut new.bones {
		if !names.contains(&b.parent) {
			b.parent.clear();
			b.connected = false;
		}
	}
	be::remove(x, &l, false);
	let new = s.doc.armatures.add(new);
	let mut c = s.doc.objects.get(o).unwrap().clone();
	c.pose.retain(|k, _| names.contains(k));
	c.data = Some(new.into());
	c.anim = AnimData::default();
	if !a.name.is_empty() {
		c.name = a.name;
	}
	let id = s.doc.spawn(c, None);
	prune(s, arm);
	Ok(json!({ "object": s.doc.objects.get(id).unwrap().name, "bones": names }))
}

pub fn register(r: &mut Registry) {
	r.add::<Create, _, _>("armature.create", "Armature", "Make an armature from a list of bones, given by head, tail and parent; or with one bone at the 3D cursor.", |s, a| {
		let mut x = Armature { name: a.name.clone(), ..Default::default() };
		if a.bones.is_empty() {
			build(&mut x, &[BoneSpec { name: "Bone".into(), ..Default::default() }])?;
		}
		build(&mut x, &a.bones)?;
		let at = a.location.map(v3).unwrap_or(if a.bones.is_empty() { s.doc.active_scene().cursor.location } else { Vec3::ZERO });
		let id = s.doc.armatures.add(x);
		commands::add_object(s, Object { location: at, ..Object::new(&a.name, Some(id.into())) })?;
		if a.symmetrize {
			symmetrize(s, Symmetrize::default())?;
		}
		let x = s.doc.armatures.get(id).unwrap();
		Ok(json!({ "name": s.doc.objects.get(s.active()?).unwrap().name, "bones": x.bones.iter().map(|b| &b.name).collect::<Vec<_>>() }))
	})
	.menu("Add");
	r.add::<AddBones, _, _>("armature.add_bones", "Add Bones", "Add bones from a list to an armature.", |s, a| {
		let (_, arm) = armature(s, &a.armature)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let l = build(x, &a.bones)?;
		select_ends(x, &whole(&l));
		Ok(json!({ "bones": names_of(x, &l) }))
	});
	r.add::<AddBone, _, _>("bone.add", "Add Bone", "Add one bone.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let cursor = into_bones(s, o)?.transform_point3(s.doc.active_scene().cursor.location);
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let name = be::free_name(x, &a.name);
		let head = a.head.or(a.parent.is_empty().then(|| list3(cursor)));
		let i = build(x, &[BoneSpec { name: name.clone(), parent: a.parent, head, tail: a.tail, ..Default::default() }])?[0];
		select_ends(x, &[(i, false, true)]);
		Ok(json!({ "bone": name }))
	})
	.keys(&["armature:Shift+A"])
	.menu("Armature")
	.poll(need_armature);
	r.add::<List, _, _>("bone.list", "List Bones", "Head, tail, parent and roll of the bones.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let x = s.doc.armatures.get(arm).unwrap();
		let all: Vec<String> = x.bones.iter().map(|b| b.name.clone()).collect();
		let l = if a.bones.is_empty() { all } else { crate::keys::pick_names(&all, &a.bones)? };
		let (_, w, pose) = super::posed(&s.doc, o);
		let out: Vec<Json> = l
			.iter()
			.map(|n| {
				let i = x.bone_index(n).unwrap();
				let b = &x.bones[i];
				let (h, t) = if a.posed { let m = w * pose[i]; (m.w_axis.truncate(), m.transform_point3(Vec3::Y * b.length())) } else { (b.head, b.tail) };
				json!({ "name": n, "parent": b.parent, "connected": b.connected, "head": list3(h), "tail": list3(t), "roll": b.roll.to_degrees(), "length": b.length(), "deform": b.deform, "collection": b.collection })
			})
			.collect();
		Ok(json!(out))
	})
	.no_undo();
	r.add::<TransformBones, _, _>("armature.transform", "Transform Bones", "Move, turn and scale the selected bones, heads and tails at rest. Connected bones stay together.", transform).menu("Armature/Transform").poll(need_armature);
	r.add::<Extrude, _, _>("bone.extrude", "Extrude", "Grow new bones out of tails and heads.", extrude).keys(&["armature:E"]).menu("Armature").drag(Drag::Vector("offset")).wheel("count").poll(need_armature);
	r.add::<Extrude, _, _>("bone.extrude_mirrored", "Extrude Forked", "Grow a pair of bones, left and right.", |s, a| extrude(s, Extrude { mirror: Some(true), ..a })).keys(&["armature:Shift+E"]).menu("Armature").drag(Drag::Vector("offset")).poll(need_armature);
	r.add::<Subdivide, _, _>("bone.subdivide", "Subdivide", "Cut bones into pieces of equal length.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let mut out = Vec::new();
		for i in l {
			out.extend(be::subdivide(x, i, a.cuts.clamp(1, 1000) as usize));
		}
		select_ends(x, &whole(&out));
		Ok(json!({ "bones": names_of(x, &out) }))
	})
	.menu("Armature")
	.wheel("cuts")
	.poll(need_armature);
	r.add::<Parent, _, _>("bone.parent", "Make Parent", "Hang bones on another bone, where they are or joined to its tail.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let x = s.doc.armatures.get(arm).unwrap();
		let p = if a.parent.is_empty() { active(x)? } else { x.bone_index(&a.parent).ok_or_else(|| anyhow!("no bone '{}'", a.parent))? };
		let l: Vec<usize> = picked(s, o, arm, &a.bones)?.into_iter().filter(|i| *i != p).collect();
		let rig = super::rig(s, arm)?;
		for &i in &l {
			if rig.chain(p, 0).contains(&(i as u32)) {
				bail!("'{}' hangs on '{}' already; the other way round would be a circle", rig.names[p], rig.names[i]);
			}
		}
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let name = x.bones[p].name.clone();
		for &i in &l {
			x.bones[i].parent.clone_from(&name);
			x.bones[i].connected = a.connected;
			if a.connected {
				// the whole bone moves to the tail
				let d = x.bones[p].tail - x.bones[i].head;
				be::transform(&mut x.bones[i], Mat4::from_translation(d));
			}
		}
		be::settle(x);
		Ok(json!({ "bones": l.len(), "parent": name }))
	})
	.keys(&["armature:Ctrl+P"])
	.menu("Armature/Parent")
	.poll(need_armature);
	r.add::<Unparent, _, _>("bone.unparent", "Clear Parent", "Take bones off their parents, or only off the tails.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		for &i in &l {
			x.bones[i].connected = false;
			if !a.disconnect_only {
				x.bones[i].parent.clear();
			}
		}
		Ok(json!({ "bones": l.len() }))
	})
	.keys(&["armature:Alt+P"])
	.menu("Armature/Parent")
	.poll(need_armature);
	r.add::<Roll, _, _>("bone.recalc_roll", "Recalculate Roll", "Turn bones about their own axis so that their Z axis points somewhere sensible.", roll).keys(&["armature:Shift+N"]).menu("Armature/Bone Roll").poll(need_armature);
	r.add::<Roll, _, _>("bone.roll", "Set Bone Roll", "Turn bones about their own axis by an angle in degrees.", |s, a| roll(s, Roll { to: "angle".into(), ..a })).keys(&["armature:Ctrl+R"]).menu("Armature/Bone Roll").poll(need_armature);
	r.add::<Pick, _, _>("bone.clear_roll", "Clear Roll", "Set the roll of bones to zero.", |s, a| roll(s, Roll { armature: a.armature, bones: a.bones, to: "angle".into(), ..Default::default() })).keys(&["armature:Alt+R"]).menu("Armature/Bone Roll").poll(need_armature);
	r.add::<Pick, _, _>("bone.switch_direction", "Switch Direction", "Swap heads and tails. Chains turn round as a whole.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let old = x.bones.clone();
		let on = |n: &str| l.iter().any(|i| old[*i].name == n);
		for &i in &l {
			let b = &old[i];
			let z = b.rest().z_axis.truncate();
			// what was the child becomes the parent
			let kid = old.iter().find(|c| c.parent == b.name && c.connected && on(&c.name));
			let c = &mut x.bones[i];
			(c.head, c.tail) = (b.tail, b.head);
			c.roll = be::roll_to(c.head, c.tail, z).unwrap_or(-b.roll);
			(c.parent, c.connected) = kid.map_or((String::new(), false), |k| (k.name.clone(), true));
		}
		// the first bone of the turned chain hangs where the old first one did
		for &i in &l {
			if x.bones[i].parent.is_empty() {
				let mut k = i;
				while let Some(p) = old.iter().position(|p| p.name == old[k].parent && old[k].connected && on(&p.name)) {
					k = p;
				}
				x.bones[i].parent.clone_from(&old[k].parent);
			}
		}
		for (i, b) in old.iter().enumerate() {
			if b.connected && on(&b.parent) && !l.contains(&i) {
				x.bones[i].connected = false;
			}
		}
		be::settle(x);
		Ok(json!({ "bones": l.len() }))
	})
	.keys(&["armature:Alt+F"])
	.menu("Armature")
	.poll(need_armature);
	r.add::<Symmetrize, _, _>("armature.symmetrize", "Symmetrize", "Make the other side like this one: bones, their constraints and drivers. Goes by the names: arm.L makes arm.R.", symmetrize).menu("Armature").poll(need_armature);
	r.add::<Fill, _, _>("bone.fill", "Fill Between Joints", "Put a bone between two selected joints, or between one and the 3D cursor.", fill).keys(&["armature:F"]).menu("Armature").poll(need_armature);
	r.add::<Delete, _, _>("bone.delete", "Delete Bones", "Remove bones. Their children go to the next bone up.", |s, a| delete(s, a, false)).keys(&["armature:X", "armature:Delete"]).menu("Armature/Delete").poll(need_armature);
	r.add::<Delete, _, _>("bone.dissolve", "Dissolve Bones", "Remove bones and let their neighbours fill the gap.", |s, a| delete(s, a, true)).keys(&["armature:Ctrl+X"]).menu("Armature/Delete").poll(need_armature);
	r.add::<Duplicate, _, _>("bone.duplicate", "Duplicate Bones", "Copy bones with their constraints.", duplicate).keys(&["armature:Shift+D"]).menu("Armature").drag(Drag::Vector("offset")).poll(need_armature);
	r.add::<Pick, _, _>("bone.split", "Split", "Cut the selected bones off from all others.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let names = names_of(x, &l);
		let mut n = 0;
		for b in &mut x.bones {
			if !b.parent.is_empty() && names.contains(&b.name) != names.contains(&b.parent) {
				b.parent.clear();
				b.connected = false;
				n += 1;
			}
		}
		Ok(json!({ "cuts": n }))
	})
	.keys(&["armature:Y"])
	.menu("Armature")
	.poll(need_armature);
	r.add::<Pick, _, _>("bone.align", "Align Bones", "Turn the selected bones into the direction of the active one.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let k = active(x)?;
		let (d, z) = ((x.bones[k].tail - x.bones[k].head).normalize_or(Vec3::Y), x.bones[k].rest().z_axis.truncate());
		let mut n = 0;
		for &i in l.iter().filter(|i| **i != k) {
			let b = &mut x.bones[i];
			b.tail = b.head + d * b.length();
			b.roll = be::roll_to(b.head, b.tail, z).unwrap_or(b.roll);
			n += 1;
		}
		be::settle(x);
		Ok(json!({ "bones": n }))
	})
	.keys(&["armature:Ctrl+Alt+A"])
	.menu("Armature")
	.poll(need_armature);
	r.add::<Rename, _, _>("bone.rename", "Rename Bone", "Give a bone another name. Vertex groups, animation, constraints and drivers follow.", |s, a| {
		let (_, arm) = armature(s, &a.armature)?;
		let i = s.doc.armatures.get(arm).unwrap().bone_index(&a.bone).ok_or_else(|| anyhow!("no bone '{}'", a.bone))?;
		rename_with(s, arm, &[(i, a.name)])
	});
	r.add::<Names, _, _>("bone.names", "Rename Bones", "Change many names: replace text, add a prefix or suffix, give sides by the place.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get(arm).unwrap();
		let mut out = Vec::new();
		for i in l {
			let b = &x.bones[i];
			let mut n = if a.find.is_empty() { b.name.clone() } else { b.name.replace(&a.find, &a.replace) };
			if !a.side.is_empty() {
				let k = ["x", "y", "z"].iter().position(|x| *x == a.side).ok_or_else(|| anyhow!("side: '{}' is not one of x, y, z", a.side))?;
				let v = if b.head[k].abs() > 1e-4 { b.head[k] } else { b.tail[k] };
				let (l, r) = [("L", "R"), ("Bk", "Fr"), ("Top", "Bot")][k];
				if v.abs() > 1e-4 && names::side_of(&n) == 0 {
					n = format!("{n}.{}", if v > 0.0 { l } else { r });
				}
			}
			out.push((i, format!("{}{n}{}", a.prefix, a.suffix)));
		}
		rename_with(s, arm, &out)
	})
	.menu("Armature/Names")
	.poll(need_armature);
	r.add::<Pick, _, _>("bone.flip_names", "Flip Names", "Swap left and right in the names of bones.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let x = s.doc.armatures.get(arm).unwrap();
		// a bone that takes the name of another one hands over its own
		let mut l: Vec<usize> = picked(s, o, arm, &a.bones)?.into_iter().filter(|i| names::side_of(&x.bones[*i].name) != 0).collect();
		for k in l.clone() {
			if let Some(j) = x.bone_index(&names::flip(&x.bones[k].name)).filter(|j| !l.contains(j)) {
				l.push(j);
			}
		}
		let l: Vec<(usize, String)> = l.into_iter().map(|i| (i, names::flip(&x.bones[i].name))).collect();
		rename_with(s, arm, &l)
	})
	.menu("Armature/Names")
	.poll(need_armature);
	r.add::<SetBones, _, _>("bone.set", "Bone Settings", "Change settings of bones: ends, roll, deform, inheritance, bendy segments, envelopes.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		for h in [&a.handle_in, &a.handle_out].into_iter().flatten().filter(|h| !h.is_empty()) {
			if x.bone(h).is_none() {
				bail!("no bone '{h}'");
			}
		}
		if let Some(m) = a.inherit_scale.as_ref().filter(|m| !matches!(m.as_str(), "full" | "none" | "average" | "aligned" | "fix_shear")) {
			bail!("inherit_scale: '{m}' is not one of full, none, average, aligned, fix_shear");
		}
		for &i in &l {
			if let Some(h) = a.head.map(v3) {
				let up = if x.bones[i].connected { x.bone_index(&x.bones[i].parent) } else { None };
				if let Some(p) = up {
					let head = x.bones[p].head;
					set_ends(&mut x.bones[p], head, h);
				}
				let t = x.bones[i].tail;
				set_ends(&mut x.bones[i], h, t);
			}
			if let Some(t) = a.tail.map(v3) {
				let h = x.bones[i].head;
				set_ends(&mut x.bones[i], h, t);
			}
			let b = &mut x.bones[i];
			b.roll = a.roll.map_or(b.roll, f32::to_radians);
			macro_rules! set { ($($f:ident),*) => { $(if let Some(v) = &a.$f { b.$f = v.clone(); })* } }
			set!(deform, inherit_rotation, inherit_scale, local_location, segments, handle_in, handle_out, envelope_distance, envelope_weight, head_radius, tail_radius);
			b.segments = b.segments.clamp(1, 32);
			if let Some(k) = a.scale_envelope {
				(b.head_radius, b.tail_radius, b.envelope_distance) = (b.head_radius * k, b.tail_radius * k, b.envelope_distance * k);
			}
			if let Some(n) = a.length.filter(|n| *n > 1e-6) {
				b.tail = b.head + (b.tail - b.head).normalize_or(Vec3::Y) * n;
			}
		}
		be::settle(x);
		Ok(json!({ "bones": l.len() }))
	});
	r.add::<Select, _, _>("bone.select", "Select Bones", "Choose bones by name, pattern or collection.", select).keys(&["armature:A", "pose:A"]).menu("Select").poll(need_armature);
	r.add::<Whose, _, _>("bone.select_none", "Select None", "Take all bones out of the selection.", |s, a| select(s, Select { mode: "none".into(), armature: a.armature, ..Default::default() })).keys(&["armature:Alt+A", "pose:Alt+A"]).menu("Select").poll(need_armature);
	r.add::<Whose, _, _>("bone.select_invert", "Invert Selection", "Select the bones that are not selected and leave the others.", |s, a| select(s, Select { mode: "invert".into(), armature: a.armature, ..Default::default() })).keys(&["armature:Ctrl+I", "pose:Ctrl+I"]).menu("Select").poll(need_armature);
	r.add::<Hierarchy, _, _>("bone.select_related", "Select Related Bones", "Go from the selected bones to parents, children, whole chains or the other side.", hierarchy).keys(&["armature:L", "pose:L"]).menu("Select").poll(need_armature);
	r.add::<Hierarchy, _, _>("bone.select_parent", "Select Parent Bone", "Go to the parents of the selected bones.", |s, a| hierarchy(s, Hierarchy { to: "parent".into(), ..a })).keys(&["armature:[", "pose:["]).menu("Select").poll(need_armature);
	r.add::<Hierarchy, _, _>("bone.select_child", "Select Child Bone", "Go to the children of the selected bones.", |s, a| hierarchy(s, Hierarchy { to: "child".into(), ..a })).keys(&["armature:]", "pose:]"]).menu("Select").poll(need_armature);
	r.add::<Hierarchy, _, _>("bone.select_mirror", "Select Mirror", "Go to the same bones on the other side.", |s, a| hierarchy(s, Hierarchy { to: "mirror".into(), ..a })).keys(&["armature:Ctrl+Shift+M", "pose:Ctrl+Shift+M"]).menu("Select").poll(need_armature);
	r.add::<Similar, _, _>("bone.select_similar", "Select Similar Bones", "Bones that are like the active one.", similar).keys(&["armature:Shift+G", "pose:Shift+G"]).menu("Select").poll(need_armature);
	r.add::<Hide, _, _>("bone.hide", "Hide Bones", "Hide bones in the viewport.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let mut gone = Vec::new();
		for (i, b) in x.bones.iter_mut().enumerate() {
			if l.contains(&i) != a.unselected {
				(b.hidden, b.selected, b.select_head, b.select_tail) = (true, false, false, false);
				gone.push(b.name.clone());
			}
		}
		let x = s.doc.objects.get_mut(o).unwrap();
		gone.iter().for_each(|n| if let Some(p) = x.pose.get_mut(n) { p.selected = false });
		Ok(json!({ "bones": gone.len() }))
	})
	.keys(&["armature:H", "pose:H"])
	.menu("Armature/Show")
	.poll(need_armature);
	r.add::<Pick, _, _>("bone.show", "Show Hidden Bones", "Bring hidden bones back.", |s, a| {
		let (_, arm) = armature(s, &a.armature)?;
		let mut n = 0;
		for b in s.doc.armatures.get_mut(arm).unwrap().bones.iter_mut().filter(|b| b.hidden && (a.bones.is_empty() || a.bones.iter().any(|w| commands::wild(w, &b.name)))) {
			b.hidden = false;
			n += 1;
		}
		Ok(json!({ "bones": n }))
	})
	.keys(&["armature:Alt+H", "pose:Alt+H"])
	.menu("Armature/Show")
	.poll(need_armature);
	r.add::<Collect, _, _>("bone.move_to_collection", "Move to Bone Collection", "Put bones into a collection.", |s, a| {
		let (o, arm) = armature(s, &a.armature)?;
		let l = picked(s, o, arm, &a.bones)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		if !a.collection.is_empty() && !x.collections.iter().any(|c| c.name == a.collection) {
			x.collections.push(BoneCollection { name: a.collection.clone(), ..Default::default() });
		}
		l.iter().for_each(|i| x.bones[*i].collection.clone_from(&a.collection));
		Ok(json!({ "bones": l.len() }))
	})
	.keys(&["armature:M", "pose:M"])
	.menu("Armature/Bone Collections")
	.poll(need_armature);
	r.add::<SetCollection, _, _>("armature.set_collection", "Bone Collection", "Rename, hide, colour or remove a bone collection.", |s, a| {
		let (_, arm) = armature(s, &a.armature)?;
		let x = s.doc.armatures.get_mut(arm).unwrap();
		let i = x.collections.iter().position(|c| c.name == a.collection).ok_or_else(|| anyhow!("no bone collection '{}'", a.collection))?;
		if a.remove {
			x.collections.remove(i);
			x.bones.iter_mut().filter(|b| b.collection == a.collection).for_each(|b| b.collection.clear());
			return Ok(Json::Null);
		}
		if a.solo {
			for (k, c) in x.collections.iter_mut().enumerate() {
				c.hidden = k != i;
			}
		}
		if !a.name.is_empty() {
			let name = names::unique(&a.name, |n| x.collections.iter().enumerate().any(|(k, c)| k != i && c.name == n));
			x.bones.iter_mut().filter(|b| b.collection == a.collection).for_each(|b| b.collection.clone_from(&name));
			x.collections[i].name = name;
		}
		let c = &mut x.collections[i];
		c.hidden = a.hidden.unwrap_or(c.hidden);
		c.color = a.color.map_or(c.color, v3);
		Ok(json!({ "collection": c.name }))
	})
	.menu("Armature/Bone Collections");
	r.add::<Join, _, _>("armature.join", "Join Armatures", "Put the bones of other armatures into the active one. Poses, constraints and skinned meshes come along.", join).menu("Armature").poll(need_armature);
	r.add::<Separate, _, _>("armature.separate", "Separate Bones", "Move bones into a new armature object.", separate).keys(&["armature:P"]).menu("Armature").poll(need_armature);
}


