//! drawing.bind_armature, cages and puppet pins: 2D rigs.
use super::*;
use crate::{geo, keys, rig};
use serde_json::json;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Bind {
	/// Drawing object; empty = the active one
	object: String,
	/// Layers, * and ? stand for anything; empty = all
	layers: Vec<String>,
	/// Armature object whose bones move the drawing
	armature: String,
	/// How sharply the weights change from bone to bone; higher = stiffer
	falloff: Option<f32>,
	/// Keep the thickness of bent limbs
	keep_volume: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Weights {
	#[serde(flatten)]
	pick: Pick,
	/// Bone or group
	group: String,
	/// 0 to 1, for the selected points or all
	weight: Option<f32>,
	/// Add instead of replacing
	add: bool,
	/// Take the group away
	remove: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Cage {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer; empty = the active one
	layer: String,
	/// Corners of the cage; empty = round the drawing
	points: Vec<[f32; 2]>,
	/// Extra corners on every side of a cage made round the drawing
	#[schemars(range(max = 64))]
	cuts: Option<usize>,
	/// lattice: a grid of points in the scene; cage: corners in the drawing
	kind: String,
	/// lattice: points across and up
	resolution: Option<[i32; 2]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Pins {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer; empty = the active one
	layer: String,
	/// Places of the pins
	at: Vec<[f32; 2]>,
	/// Cells across the drawing; more bend more smoothly
	cells: Option<i64>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Drive {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer; empty = the active one
	layer: String,
	/// Number of the pin or cage corner, from 0
	index: usize,
	/// Where it goes
	to: [f32; 2],
	/// Pin: turn the surroundings by these degrees
	turn: Option<f32>,
	/// Key it at the present frame
	key: bool,
	/// linear, smooth, ease_out ...
	ease: String,
}

fn put_modifier(l: &mut DrawingLayer, kind: &str, name: &str, set: Vec<(&str, Value)>) -> Result<String> {
	let d = defs::def(DefKind::Modifier, kind).ok_or_else(|| anyhow!("the drawing modifiers are not registered; call r3d_2d::init first"))?;
	let name = unique(name, l.modifiers.iter().map(|m| m.name.as_str()));
	let mut params = d.defaults();
	for (k, v) in set {
		debug_assert!(d.prop(k).is_some(), "{kind} has no {k}");
		params.insert(k.into(), v);
	}
	l.modifiers.push(Modifier { name: name.clone(), kind: kind.into(), params, ..Default::default() });
	Ok(name)
}
/// Box of what a layer shows now, without its modifiers.
fn extent(s: &Session, id: Id<Drawing>, li: usize) -> Result<(Vec2, Vec2)> {
	let d = s.doc.drawings.get(id).unwrap();
	let c = Ctx::new(&s.doc, d, now(s));
	let bare = DrawingLayer { modifiers: Vec::new(), ..d.layers[li].clone() };
	let b = eval::pieces(&c, &bare).into_iter().filter_map(|p| geo::tight(&eval::plain(p))).fold(None, |a: Option<(Vec3, Vec3)>, b| Some(a.map_or(b, |a| (a.0.min(b.0), a.1.max(b.1)))));
	let b = b.ok_or_else(|| anyhow!("the layer shows nothing at this frame"))?;
	Ok((b.0.truncate(), b.1.truncate()))
}
fn drive(s: &mut Session, a: Drive) -> Result<Json> {
	let (_, id) = drawing_of(s, &a.object)?;
	let t = now(s);
	let li = writable(s.doc.drawings.get(id).unwrap(), &a.layer)?;
	let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
	let m = l.modifiers.iter_mut().rfind(|m| matches!(m.kind.as_str(), "draw_pins" | "draw_cage")).ok_or_else(|| anyhow!("the layer has no pins or cage; add them first"))?;
	let to = Value::Vec2(a.to.into());
	let base = format!("{}/modifiers/{}/params", keys::layer(&l.name), reflect::seg(&m.name));
	let path;
	let mut angle = None;
	if m.kind == "draw_pins" {
		let Some(Value::Map(v)) = m.params.get_mut("pins") else { bail!("the modifier '{}' has no pins", m.name) };
		let (n, name) = (v.len(), (a.index + 1).to_string());
		let Some(Value::Map(p)) = v.get_mut(&name) else { bail!("there is no pin {}; there are {n}", a.index) };
		p.insert("at".into(), to.clone());
		path = format!("{base}/pins/{name}/at");
		if let Some(r) = a.turn {
			let v = Value::Float(r.to_radians() as f64);
			p.insert("angle".into(), v.clone());
			angle = Some((format!("{base}/pins/{name}/angle"), v));
		}
	} else {
		let Some(Value::List(v)) = m.params.get_mut("points") else { bail!("the modifier '{}' has no corners", m.name) };
		let n = v.len();
		*v.get_mut(a.index).ok_or_else(|| anyhow!("there are only {n} corners"))? = to.clone();
		path = format!("{base}/points/{}", a.index);
	}
	if a.key {
		let ease = if a.ease.is_empty() { "smooth" } else { &a.ease };
		keys::set_value(&mut s.doc, id, &path, &[(t, to, ease)]);
		if let Some((p, v)) = angle {
			keys::set_value(&mut s.doc, id, &p, &[(t, v, ease)]);
		}
	}
	Ok(json!({ "path": format!("{}/{path}", s.doc.path_of(id.into())), "keyed": a.key }))
}

pub fn register(r: &mut Registry) {
	r.add::<Bind, _, _>("drawing.bind_armature", "Bind to Armature", "Let the bones of an armature move the drawing. Every point gets weights from the bones near it.", |s, a| {
		let (o, id) = drawing_of(s, &a.object)?;
		let arm = s.object(&a.armature)?;
		if arm == o || s.doc.objects.get(arm).and_then(|x| x.data_id::<Armature>()).is_none() {
			bail!("name an armature object in `armature`");
		}
		let doc = s.doc.clone();
		let d = doc.drawings.get(id).unwrap();
		let world = r3d_eval::World::new(&doc);
		let c = Ctx { object: o, world: Some(&world), ..Ctx::new(&doc, d, now(s)) };
		let mut n = 0;
		let mut names = Vec::new();
		for (li, l) in d.layers.iter().enumerate() {
			if l.group || l.locked || !(a.layers.is_empty() || a.layers.iter().any(|n| wild(n, &l.name))) {
				continue;
			}
			let limbs = rig::limbs(&c, arm, (world.matrix(o) * eval::layer_matrix(&c, l)).inverse() * world.matrix(arm));
			if limbs.is_empty() {
				bail!("the armature has no bones that deform");
			}
			let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
			for f in &mut l.frames {
				for t in f.strokes.iter_mut() {
					// live shapes get their weights while they are drawn
					if t.kind.is_empty() {
						settle(t);
						rig::bind(t, &Mat4::IDENTITY, &limbs, a.falloff.unwrap_or(4.0));
						n += 1;
					}
				}
			}
			l.modifiers.retain(|m| m.kind != "draw_armature");
			put_modifier(l, "draw_armature", "Armature", vec![("object", Value::Ref(arm.into())), ("keep_volume", a.keep_volume.unwrap_or(true).into())])?;
			names.push(l.name.clone());
		}
		if names.is_empty() {
			bail!("no unlocked layer matches");
		}
		Ok(json!({ "strokes": n, "layers": names }))
	})
	.menu("Stroke/Rig")
	.poll(has_drawing);
	r.add::<Weights, _, _>("stroke.weights", "Point Weights", "Set how much points belong to a bone or a group.", |s, a| {
		if a.group.is_empty() {
			bail!("name the bone or group in `group`");
		}
		let w = a.weight.unwrap_or(1.0).clamp(0.0, 1.0);
		let mut n = 0;
		edit(s, &a.pick, |t| {
			if a.remove {
				t.groups.remove(&a.group);
				return Ok(true);
			}
			let k = t.points.len();
			let some = t.point_selected.iter().any(|x| *x != 0);
			let old = t.groups.get(&a.group).filter(|g| g.len() == k).cloned().unwrap_or_else(|| vec![0.0; k].into());
			let new: Vec<f32> = old
				.iter()
				.enumerate()
				.map(|(i, x)| if some && t.point_selected.get(i).is_none_or(|x| *x == 0) { *x } else { n += 1; if a.add { (x + w).min(1.0) } else { w } })
				.collect();
			t.groups.insert(a.group.clone(), new.into());
			Ok(true)
		})?;
		Ok(json!({ "points": n }))
	})
	.menu("Stroke/Rig")
	.poll(has_drawing);

	r.add::<Cage, _, _>("drawing.add_cage", "Add Warp Cage", "A cage or a lattice round a layer; moving its points bends the drawing.", |s, a| {
		let (o, id) = drawing_of(s, &a.object)?;
		let li = writable(s.doc.drawings.get(id).unwrap(), &a.layer)?;
		let (lo, hi) = if a.points.is_empty() || a.kind == "lattice" { extent(s, id, li)? } else { (Vec2::ZERO, Vec2::ONE) };
		let pad = (hi - lo).max_element().max(1e-4) * 0.05;
		let (lo, hi) = (lo - pad, hi + pad);
		match a.kind.as_str() {
			"" | "cage" => {
				let ring: Vec<Vec2> = if a.points.is_empty() {
					let c = [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)];
					let k = a.cuts.unwrap_or(1) + 1;
					(0..4).flat_map(|i| (0..k).map(move |j| c[i].lerp(c[(i + 1) % 4], j as f32 / k as f32))).collect()
				} else {
					a.points.iter().map(|p| Vec2::from(*p)).collect()
				};
				if ring.len() < 3 {
					bail!("a cage needs at least three points");
				}
				let v = Value::List(ring.iter().map(|p| Value::Vec2(*p)).collect());
				let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
				let name = put_modifier(l, "draw_cage", "Cage", vec![("rest", v.clone()), ("points", v)])?;
				Ok(json!({ "layer": l.name, "modifier": name, "points": ring.len() }))
			}
			"lattice" => {
				let [u, v] = a.resolution.unwrap_or([4, 4]).map(|x| x.clamp(2, 64));
				let world = to_layer(s, o, id, li).inverse();
				let name = format!("{}Lattice", s.doc.objects.get(o).unwrap().name);
				let data = s.doc.lattices.add(Lattice { name: name.clone(), points_u: u, points_v: v, points_w: 1, interpolation: "bspline".into(), ..Default::default() });
				let mut x = Object { name, data: Some(data.into()), ..Default::default() };
				let size = hi - lo;
				x.set_basis(world * Mat4::from_translation(((lo + hi) * 0.5).extend(0.0)) * Mat4::from_scale(size.extend(size.max_element())));
				let obj = s.doc.spawn(x, None);
				let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
				let m = put_modifier(l, "draw_lattice", "Lattice", vec![("object", Value::Ref(obj.into()))])?;
				let layer = l.name.clone();
				Ok(json!({ "layer": layer, "modifier": m, "lattice": s.doc.objects.get(obj).unwrap().name }))
			}
			k => bail!("kind: '{k}' is neither cage nor lattice"),
		}
	})
	.menu("Stroke/Rig")
	.poll(has_drawing);
	r.add::<Pins, _, _>("drawing.add_pins", "Add Puppet Pins", "Pins that hold and move a drawing like a sheet of rubber.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		if a.at.is_empty() {
			bail!("give the places of the pins in `at`");
		}
		let li = writable(s.doc.drawings.get(id).unwrap(), &a.layer)?;
		let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
		let i = match l.modifiers.iter().rposition(|m| m.kind == "draw_pins") {
			Some(i) => i,
			None => {
				put_modifier(l, "draw_pins", "Pins", Vec::new())?;
				l.modifiers.len() - 1
			}
		};
		let m = &mut l.modifiers[i];
		if let Some(d) = a.cells {
			m.params.insert("cells".into(), Value::Int(d.clamp(4, 80)));
		}
		let e = m.params.entry("pins".into()).or_insert(Value::Map(Default::default()));
		if !matches!(e, Value::Map(_)) {
			*e = Value::Map(Default::default());
		}
		let Value::Map(v) = e else { unreachable!() };
		let first = v.len();
		for (k, p) in a.at.iter().enumerate() {
			let at = Value::Vec2((*p).into());
			v.insert((first + k + 1).to_string(), Value::Map([("rest".to_string(), at.clone()), ("at".to_string(), at)].into()));
		}
		Ok(json!({ "modifier": m.name.clone(), "pins": v.len(), "layer": l.name }))
	})
	.menu("Stroke/Rig")
	.poll(has_drawing);
	r.add::<Drive, _, _>("drawing.remove_pin", "Remove Pin", "Take a puppet pin or a corner of the cage away.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let li = writable(s.doc.drawings.get(id).unwrap(), &a.layer)?;
		let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
		let i = l.modifiers.iter().rposition(|m| matches!(m.kind.as_str(), "draw_pins" | "draw_cage")).ok_or_else(|| anyhow!("the layer has no pins or cage"))?;
		let m = &mut l.modifiers[i];
		let left = if m.kind == "draw_pins" {
			let Some(Value::Map(v)) = m.params.get_mut("pins") else { bail!("the modifier '{}' has no pins", m.name) };
			let mut all: Vec<(usize, Value)> = std::mem::take(v).into_iter().map(|(k, v)| (k.parse().unwrap_or(usize::MAX), v)).collect();
			all.sort_by_key(|x| x.0);
			let n = all.len();
			let out = a.index < n;
			if out {
				all.remove(a.index);
			}
			*v = all.into_iter().enumerate().map(|(i, (_, p))| ((i + 1).to_string(), p)).collect();
			if !out {
				bail!("there is no pin {}; there are {n}", a.index);
			}
			v.len()
		} else {
			let mut n = 0;
			for k in ["points", "rest"] {
				let Some(Value::List(v)) = m.params.get_mut(k) else { continue };
				if a.index >= v.len() || v.len() <= 3 {
					bail!("a cage keeps at least three corners; there are {}", v.len());
				}
				v.remove(a.index);
				n = v.len();
			}
			n
		};
		// a sheet without pins holds nothing
		if left == 0 {
			l.modifiers.remove(i);
		}
		Ok(json!({ "left": left }))
	})
	.menu("Stroke/Rig")
	.poll(has_drawing);
	r.add::<Drive, _, _>("drawing.move_pin", "Move Pin", "Move a puppet pin or a corner of the cage, and key it if wanted.", drive).menu("Stroke/Rig").drag(r3d_core::command::Drag::Point("to")).poll(has_drawing);
}
