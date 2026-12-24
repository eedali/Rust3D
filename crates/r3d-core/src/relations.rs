//! How objects belong together: choosing them by what they share, sharing data, making it single again; and the quick
//! changes of the 3D view (mirror, clear, subdivision level).
use crate::commands::set_world;
use crate::*;
use anyhow::{Result, bail};
use glam::{Mat4, Vec3};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};

macro_rules! words {
	($n:ident: $first:ident, $($v:ident),*) => {
		#[derive(Deserialize, JsonSchema, Default, Clone, Copy, PartialEq, Debug)]
		#[serde(rename_all = "snake_case")]
		enum $n { #[default] $first, $($v),* }
	};
}
words!(Group: Children, ChildrenRecursive, Parent, Siblings, Type, Collection, Pass, Color, Armature);
words!(Shared: Data, Material, Modifiers, Action, Instance);
words!(Give: Data, Materials, Animation, Modifiers, Constraints, Collections, Physics, Instance);
words!(Along: X, Y, Z);

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Grouped {
	/// What the chosen objects have in common with the active one: children, children_recursive, parent, siblings, type, collection, pass (index), color or armature (the meshes it moves)
	by: Group,
	/// Keep what is selected already
	extend: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Linked {
	/// data (the same mesh, curve ...), material, modifiers (the same kinds), action or instance (copies of the same collection)
	by: Shared,
	/// Keep what is selected already
	extend: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Family {
	/// true: the children, false: the parent
	children: bool,
	/// Keep what is selected already
	extend: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Link {
	/// Objects that get it. Empty: the selected ones
	objects: Vec<String>,
	/// Object it comes from. Empty: the active one
	from: String,
	/// data (they share the mesh, curve, lamp ... from then on), materials, animation, modifiers, constraints, collections, physics, instance
	what: Give,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Single {
	/// Object names. Empty: the selected objects.
	objects: Vec<String>,
	/// A mesh, curve, lamp ... of its own
	data: bool,
	/// Materials of their own as well
	materials: bool,
	/// An action of its own
	animation: bool,
}
impl Default for Single {
	fn default() -> Self {
		Single { objects: Vec::new(), data: true, materials: false, animation: false }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Mirror {
	/// Object names. Empty: the selected objects.
	objects: Vec<String>,
	/// x, y or z
	axis: Along,
	/// Along the axes of each object instead of those of the world
	local: bool,
	/// Point the mirror stands in. Default: the middle of the objects
	center: Option<[f32; 3]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Clear {
	/// Object names. Empty: the selected objects.
	objects: Vec<String>,
	/// Back to the origin (or to the parent). Nothing given = all three.
	location: bool,
	/// No rotation
	rotation: bool,
	/// Scale 1
	scale: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Level {
	/// Mesh objects. Empty: the selected objects.
	objects: Vec<String>,
	/// Steps of the subdivision, 0 to 6
	level: u32,
	/// Add to the present level instead (a negative number takes away)
	step: Option<i32>,
}
impl Default for Level {
	fn default() -> Self {
		Level { objects: Vec::new(), level: 1, step: None }
	}
}

fn choose(s: &mut Session, l: Vec<Id<Object>>, extend: bool) -> Result<Json> {
	let act = s.doc.active_scene().active;
	let mut n = Vec::new();
	for id in s.doc.scene_objects(s.doc.scene) {
		let o = s.doc.objects.get(id).unwrap();
		let hit = l.contains(&id) && !o.hide_select && !o.hide_viewport;
		if hit {
			n.push(o.name.clone());
		}
		let want = hit || extend && o.selected;
		if want != o.selected {
			s.doc.objects.get_mut(id).unwrap().selected = want;
		}
	}
	if s.doc.objects.get(act).is_none_or(|o| !o.selected)
		&& let Some(f) = n.first().and_then(|n| s.doc.find::<Object>(n))
	{
		s.doc.active_scene_mut().active = f;
	}
	Ok(json!({ "selected": n }))
}
fn grouped(s: &mut Session, a: Grouped) -> Result<Json> {
	let id = s.active()?;
	let d = &s.doc;
	let me = d.objects.get(id).unwrap();
	let below = |x: Id<Object>| {
		let mut p = d.objects.get(x).map_or(Id::NONE, |o| o.parent);
		for _ in 0..1024 {
			if p == id {
				return true;
			}
			let Some(o) = d.objects.get(p) else { return false };
			p = o.parent;
		}
		false
	};
	let homes: Vec<_> = d.collections.iter().filter(|c| c.1.objects.contains(&id)).map(|c| c.0).collect();
	let moved = |o: &Object| o.parent == id || o.modifiers.iter().any(|m| m.kind == "armature" && m.params.values().any(|v| *v == Value::Ref(id.into())));
	let l = d
		.scene_objects(d.scene)
		.into_iter()
		.filter(|x| {
			let o = d.objects.get(*x).unwrap();
			match a.by {
				Group::Children => o.parent == id,
				Group::ChildrenRecursive => below(*x),
				Group::Parent => *x == me.parent,
				Group::Siblings => o.parent == me.parent && o.parent != Id::NONE,
				Group::Type => commands::kind_name(o) == commands::kind_name(me),
				Group::Collection => homes.iter().any(|c| d.collections.get(*c).unwrap().objects.contains(x)),
				Group::Pass => o.pass_index == me.pass_index,
				Group::Color => o.color.distance(me.color) < 1e-3,
				Group::Armature => moved(o),
			}
		})
		.collect();
	choose(s, l, a.extend)
}
fn linked(s: &mut Session, a: Linked) -> Result<Json> {
	let id = s.active()?;
	let d = &s.doc;
	let me = d.objects.get(id).unwrap();
	let mats = |o: &Object| (0..64).map_while(|i| d.material_in(o, i)).collect::<Vec<_>>();
	let mine = mats(me);
	let kinds = |o: &Object| o.modifiers.iter().map(|m| m.kind.clone()).collect::<Vec<_>>();
	let nothing = match a.by {
		Shared::Data => me.data.is_none(),
		Shared::Material => mine.is_empty(),
		Shared::Modifiers => me.modifiers.is_empty(),
		Shared::Action => me.anim.action == Id::NONE,
		Shared::Instance => me.instance_collection == Id::NONE,
	};
	if nothing {
		bail!("{} has no {} that others could share", me.name, format!("{:?}", a.by).to_lowercase());
	}
	let l = d
		.scene_objects(d.scene)
		.into_iter()
		.filter(|x| {
			let o = d.objects.get(*x).unwrap();
			match a.by {
				Shared::Data => o.data == me.data,
				Shared::Material => mats(o).iter().any(|m| mine.contains(m)),
				Shared::Modifiers => kinds(o) == kinds(me),
				Shared::Action => o.anim.action == me.anim.action,
				Shared::Instance => o.instance_collection == me.instance_collection,
			}
		})
		.collect();
	choose(s, l, a.extend)
}
fn link(s: &mut Session, a: Link) -> Result<Json> {
	let from = s.object(&a.from)?;
	let me = s.doc.objects.get(from).unwrap().clone();
	let l: Vec<_> = s.targets(&a.objects)?.into_iter().filter(|o| *o != from).collect();
	if l.is_empty() {
		bail!("select the objects that get it as well; the active one is where it comes from");
	}
	let mats: Vec<Id<Material>> = (0..64).map_while(|i| s.doc.material_in(&me, i)).collect();
	let homes: Vec<_> = s.doc.collections.iter().filter(|c| c.1.objects.contains(&from)).map(|c| c.0).collect();
	let mut n = 0;
	for id in l {
		let o = s.doc.objects.get(id).unwrap();
		match a.what {
			Give::Data => {
				let (Some(x), Some(y)) = (me.data, o.data) else { continue };
				if x.kind != y.kind {
					continue;
				}
				s.doc.objects.get_mut(id).unwrap().data = Some(x);
			}
			Give::Materials => {
				if o.data.is_none() || mats.is_empty() {
					continue;
				}
				s.doc.objects.get_mut(id).unwrap().material_slots = mats.clone();
			}
			Give::Animation => {
				let x = s.doc.objects.get_mut(id).unwrap();
				x.anim.action = me.anim.action;
				x.anim.drivers = me.anim.drivers.clone();
				x.anim.nla = me.anim.nla.clone();
			}
			Give::Modifiers => s.doc.objects.get_mut(id).unwrap().modifiers = me.modifiers.clone(),
			Give::Constraints => s.doc.objects.get_mut(id).unwrap().constraints = me.constraints.clone(),
			Give::Physics => s.doc.objects.get_mut(id).unwrap().physics = me.physics.clone(),
			Give::Instance => {
				let x = s.doc.objects.get_mut(id).unwrap();
				(x.instance_kind, x.instance_collection) = (me.instance_kind, me.instance_collection);
			}
			Give::Collections => {
				for c in s.doc.collections.ids() {
					let has = s.doc.collections.get(c).unwrap().objects.contains(&id);
					match (has, homes.contains(&c)) {
						(true, false) => s.doc.collections.get_mut(c).unwrap().objects.retain(|x| *x != id),
						(false, true) => s.doc.collections.get_mut(c).unwrap().objects.push(id),
						_ => {}
					}
				}
			}
		}
		n += 1;
	}
	if n == 0 {
		bail!("none of them can take {} from {}", format!("{:?}", a.what).to_lowercase(), me.name);
	}
	Ok(json!({ "objects": n }))
}
fn single(s: &mut Session, a: Single) -> Result<Json> {
	let mut n = 0;
	for id in s.targets(&a.objects)? {
		let o = s.doc.objects.get(id).unwrap().clone();
		if a.data
			&& let Some(r) = o.data
			&& s.doc.objects.iter().any(|x| x.0 != id && x.1.data == Some(r))
			&& let Some(c) = s.doc.duplicate(r)
		{
			s.doc.objects.get_mut(id).unwrap().data = Some(c);
			n += 1;
		}
		if a.materials {
			let l: Vec<Id<Material>> = (0..64).map_while(|i| s.doc.material_in(&o, i)).collect();
			let own: Vec<Id<Material>> = l.iter().filter_map(|m| s.doc.duplicate((*m).into())?.id()).collect();
			n += own.len();
			if !own.is_empty() {
				s.doc.objects.get_mut(id).unwrap().material_slots = own;
			}
		}
		if a.animation
			&& let Some(c) = s.doc.duplicate(o.anim.action.into()).and_then(|r| r.id())
		{
			s.doc.objects.get_mut(id).unwrap().anim.action = c;
			n += 1;
		}
	}
	Ok(json!({ "copies": n }))
}
fn mirror(s: &mut Session, a: Mirror) -> Result<()> {
	let l = s.targets(&a.objects)?;
	// a child of another mirrored object goes along by itself
	let top: Vec<_> = l
		.iter()
		.copied()
		.filter(|o| {
			let mut p = s.doc.objects.get(*o).unwrap().parent;
			while let Some(x) = s.doc.objects.get(p) {
				if l.contains(&p) {
					return false;
				}
				p = x.parent;
			}
			true
		})
		.collect();
	let c = a.center.map(Vec3::from).unwrap_or_else(|| top.iter().map(|o| s.doc.world_matrix(*o).w_axis.truncate()).sum::<Vec3>() / top.len().max(1) as f32);
	let mut k = Vec3::ONE;
	k[a.axis as usize] = -1.0;
	for o in top {
		if a.local {
			let x = s.doc.objects.get_mut(o).unwrap();
			x.scale[a.axis as usize] *= -1.0;
			continue;
		}
		let w = s.doc.world_matrix(o);
		set_world(&mut s.doc, o, Mat4::from_translation(c) * Mat4::from_scale(k) * Mat4::from_translation(-c) * w);
	}
	Ok(())
}
fn clear(s: &mut Session, a: Clear) -> Result<()> {
	let all = !(a.location || a.rotation || a.scale);
	for id in s.targets(&a.objects)? {
		let o = s.doc.objects.get_mut(id).unwrap();
		if all || a.location {
			(o.location, o.delta_location) = (Vec3::ZERO, Vec3::ZERO);
		}
		if all || a.rotation {
			(o.rotation_euler, o.delta_rotation, o.rotation_quaternion) = (Vec3::ZERO, Vec3::ZERO, glam::Quat::IDENTITY);
			o.rotation_axis_angle = Object::default().rotation_axis_angle;
		}
		if all || a.scale {
			(o.scale, o.delta_scale) = (Vec3::ONE, Vec3::ONE);
		}
	}
	Ok(())
}
fn level(s: &mut Session, a: Level) -> Result<Json> {
	let mut out = Vec::new();
	let Some(d) = defs::def(DefKind::Modifier, "subdivision") else { bail!("this build has no subdivision modifier") };
	for id in s.targets(&a.objects)? {
		let o = s.doc.objects.get(id).unwrap();
		if !matches!(o.data.map(|d| d.kind), Some(DataKind::Mesh | DataKind::Curve)) {
			continue;
		}
		let at = o.modifiers.iter().rposition(|m| m.kind == "subdivision");
		let now = at.and_then(|i| o.modifiers[i].params.get("levels")).and_then(|v| v.as_i64()).unwrap_or(0);
		let want = a.step.map_or(a.level as i64, |k| now + k as i64).clamp(0, 6);
		let o = s.doc.objects.get_mut(id).unwrap();
		let i = at.unwrap_or_else(|| {
			o.modifiers.push(Modifier { name: d.label.clone(), kind: d.id.clone(), params: d.defaults(), ..Default::default() });
			o.modifiers.len() - 1
		});
		o.modifiers[i].params.insert("levels".into(), want.into());
		let r = o.modifiers[i].params.get("render_levels").and_then(|v| v.as_i64()).unwrap_or(0);
		o.modifiers[i].params.insert("render_levels".into(), r.max(want).into());
		out.push(json!({ "object": o.name, "level": want }));
	}
	if out.is_empty() {
		bail!("select meshes");
	}
	Ok(Json::Array(out))
}

pub fn register(r: &mut Registry) {
	r.add::<Grouped, _, _>("object.select_grouped", "Select Grouped", "Choose the objects that belong together with the active one: its children, parent, siblings, the same type or collection.", grouped).menu("Select");
	r.add::<Linked, _, _>("object.select_linked", "Select Linked", "Choose the objects that share something with the active one: mesh, material, modifiers, action.", linked).menu("Select");
	r.add::<Family, _, _>("object.select_hierarchy", "Select Hierarchy", "Go to the parent or to the children of the selected objects.", |s, a| {
		let sel = s.doc.selected();
		let l: Vec<_> = if a.children { s.doc.scene_objects(s.doc.scene).into_iter().filter(|o| sel.contains(&s.doc.objects.get(*o).unwrap().parent)).collect() } else { sel.iter().map(|o| s.doc.objects.get(*o).unwrap().parent).filter(|p| s.doc.objects.get(*p).is_some()).collect() };
		if l.is_empty() {
			bail!("{}", if a.children { "nothing selected has children" } else { "nothing selected has a parent" });
		}
		if !a.extend {
			s.doc.active_scene_mut().active = l[0];
		}
		choose(s, l, a.extend)
	})
	.menu("Select");
	r.add::<Link, _, _>("object.link_data", "Link Data", "Give the selected objects what the active one has: the same mesh or lamp, its materials, animation, modifiers, constraints, collections or physics.", link).menu("Object/Relations");
	r.add::<Single, _, _>("object.single_user", "Make Single User", "Objects that share their data with others get a copy of their own.", single).menu("Object/Relations");
	r.add::<Mirror, _, _>("object.mirror", "Mirror", "Turn objects over at a mirror that stands square to an axis.", mirror).menu("Object");
	r.add::<Clear, _, _>("object.clear_transform", "Clear Transform", "Back to the origin, without rotation, at scale 1; deltas as well.", clear).menu("Object");
	r.add::<Level, _, _>("object.subdivision_set", "Subdivision Level", "Smooth meshes with a subdivision modifier of this level; it is added when there is none.", level).menu("Object/Modifiers");
}
