//! layer.*: the stack of layers, their looks, masks, effects, depth and time.
use super::*;
use crate::{keys, modify, tween};
use r3d_core::command::Drag;
use serde_json::json;

/// Which layers.
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Layers {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer names, * and ? stand for anything; empty = the active layer
	layers: Vec<String>,
}
impl Layers {
	fn find(&self, s: &Session) -> Result<(Id<Object>, Id<Drawing>, Vec<usize>)> {
		let (o, id) = drawing_of(s, &self.object)?;
		let d = s.doc.drawings.get(id).unwrap();
		let mut v = Vec::new();
		if self.layers.is_empty() {
			v.push(layer_of(d, "")?);
		}
		for n in &self.layers {
			let k = v.len();
			v.extend((0..d.layers.len()).filter(|i| wild(n, &d.layers[*i].name)));
			if v.len() == k {
				layer_of(d, n)?;
			}
		}
		v.sort_unstable();
		v.dedup();
		Ok((o, id, v))
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	/// Drawing object; empty = the active one
	object: String,
	/// Name of the layer
	name: String,
	/// A folder for other layers instead of a layer
	group: bool,
	/// Name of the group it goes into; default: that of the active layer
	parent: Option<String>,
	/// At the bottom of the stack instead of above the active layer
	bottom: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Copy {
	#[serde(flatten)]
	which: Layers,
	/// Copy the settings and leave the drawings out
	empty: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Move {
	#[serde(flatten)]
	which: Layers,
	/// Steps up (positive) or down
	by: i32,
	/// Put them right above this layer
	above: String,
	/// Put them right below this layer
	below: String,
	/// Move into this group; "-" = out of any group
	parent: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Named {
	#[serde(flatten)]
	which: Layers,
	/// New name
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Set {
	#[serde(flatten)]
	which: Layers,
	/// Show it
	visible: Option<bool>,
	/// Protect it from changes
	locked: Option<bool>,
	/// Show only soloed layers
	solo: Option<bool>,
	/// 0 to 1
	opacity: Option<f32>,
	/// normal, multiply, screen, overlay, add, subtract, darken, lighten, color_dodge, color_burn, hard_light, soft_light, difference, exclusion, hue, saturation, color, luminosity
	blend: String,
	/// Colour laid over everything in the layer
	tint: Option<Color>,
	/// Strength of the tint
	tint_factor: Option<f32>,
	/// Shift of the layer
	location: Option<[f32; 3]>,
	/// Degrees
	rotation: Option<[f32; 3]>,
	/// Size of the layer, 1 = as drawn
	scale: Option<[f32; 3]>,
	/// Point that turning and scaling leave in place
	pivot: Option<[f32; 3]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Toggle {
	#[serde(flatten)]
	which: Layers,
	/// Default: the opposite of now
	on: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Mask {
	#[serde(flatten)]
	which: Layers,
	/// Layers whose picture limits this one; empty = the layer below
	by: Vec<String>,
	/// Show where the mask is empty
	invert: Option<bool>,
	/// Use the brightness of the mask instead of its opacity
	luma: Option<bool>,
	/// Hide the mask layers themselves (default true)
	mask_only: Option<bool>,
	/// Take the masks off again
	remove: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Depth {
	#[serde(flatten)]
	which: Layers,
	/// Distance behind (+) or in front of (-) the drawing plane
	depth: f32,
	/// Several layers: distance from one to the next, the upper ones nearer
	step: f32,
	/// Scale the layers so that they look the same from the scene camera
	keep_size: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct CameraMove {
	/// Camera; empty = that of the scene
	camera: String,
	/// truck (sideways), pedestal (up), dolly (forward), zoom (focal length, in mm)
	kind: String,
	/// Distance along the camera's own axis, or change of the focal length
	amount: f32,
	/// First frame; default: the present one
	start: Option<f64>,
	/// Frames it takes
	duration: Option<f64>,
	/// linear, smooth, ease_in, ease_out, ease_in_out, expo_in_out ...
	ease: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Follow {
	#[serde(flatten)]
	which: Layers,
	/// Object the layers move with; empty = none
	target: String,
	/// Bone of an armature
	bone: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Item {
	#[serde(flatten)]
	which: Layers,
	/// Name in the list of effects or modifiers
	name: String,
	/// New place in the list
	index: usize,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddItem {
	#[serde(flatten)]
	which: Layers,
	/// See defs.list {kind: effect} or, for modifiers, the ids starting with draw_ of {kind: modifier}
	kind: String,
	/// Name in the stack; default: that of the kind
	name: String,
	/// Settings by name
	params: Settings,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Time {
	#[serde(flatten)]
	which: Layers,
	/// Start this many frames later
	offset: Option<f32>,
	/// Playing speed; 0.5 = half as fast
	speed: Option<f32>,
	/// none, loop, ping_pong
	repeat: String,
	/// Frames that repeat: first, and the one after the last
	range: Option<[f32; 2]>,
	/// Free timing: pairs of [scene frame, frame of the layer that shows then]
	remap: Vec<[f64; 2]>,
	/// How the remapping goes from pair to pair: linear, smooth, hold ...
	ease: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct LipSync {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer with one named drawing per mouth shape; empty = the active one
	layer: String,
	/// Pairs of [time, name of the mouth drawing]
	cues: Vec<(f64, String)>,
	/// The same as text, one `time name` per line, as Rhubarb and Papagayo write it
	text: String,
	/// The times are frames, not seconds
	frames: bool,
	/// Frame at which the sound starts; default: the start of the scene
	start: Option<f64>,
	/// Names in the list to names of drawings: {"A": "closed", "X": "rest"}
	map: BTreeMap<String, String>,
	/// Add to the cues that are there
	append: bool,
}

/// Names of all layers inside groups of `v`, themselves included.
fn family(d: &Drawing, v: &[usize]) -> Vec<usize> {
	let mut on: Vec<bool> = (0..d.layers.len()).map(|i| v.contains(&i)).collect();
	for _ in 0..d.layers.len() {
		let mut more = false;
		for i in 0..d.layers.len() {
			if !on[i] && d.layers.iter().enumerate().any(|(j, p)| on[j] && p.group && p.name == d.layers[i].parent) {
				on[i] = true;
				more = true;
			}
		}
		if !more {
			break;
		}
	}
	(0..on.len()).filter(|i| on[*i]).collect()
}
fn rename(s: &mut Session, id: Id<Drawing>, i: usize, want: &str) -> String {
	let d = s.doc.drawings.get(id).unwrap();
	let old = d.layers[i].name.clone();
	let new = unique(want, d.layers.iter().enumerate().filter(|x| x.0 != i).map(|x| x.1.name.as_str()));
	if new == old {
		return new;
	}
	let d = s.doc.drawings.get_mut(id).unwrap();
	d.layers[i].name = new.clone();
	if d.active_layer == old {
		d.active_layer = new.clone();
	}
	for l in &mut d.layers {
		if l.parent == old {
			l.parent = new.clone();
		}
		l.masks.iter_mut().filter(|m| **m == old).for_each(|m| *m = new.clone());
	}
	keys::renamed(&mut s.doc, id, &keys::layer(&old), &keys::layer(&new));
	new
}
fn names(d: &Drawing, v: &[usize]) -> Vec<String> {
	v.iter().map(|i| d.layers[*i].name.clone()).collect()
}
/// Strokes of one drawing carried from one layer into another, keeping place and opacity.
fn carried(c: &Ctx, from: &DrawingLayer, to: &DrawingLayer, v: &[Stroke]) -> Vec<Stroke> {
	let m = eval::layer_matrix(c, to).inverse() * eval::layer_matrix(c, from);
	let same = m.abs_diff_eq(Mat4::IDENTITY, 1e-6);
	v.iter()
		.map(|s| {
			let mut s = if same { s.clone() } else { settled(s) };
			if !same {
				eval::transform(&mut s, &m);
			}
			s.alpha *= from.opacity / to.opacity.max(1e-3);
			s.modifiers.extend(from.modifiers.iter().cloned());
			s
		})
		.collect()
}
/// `from` goes into `to`, which lies below it.
fn merge(s: &mut Session, id: Id<Drawing>, to: usize, from: usize) {
	let d = s.doc.drawings.get(id).unwrap();
	let c = Ctx::new(&s.doc, d, now(s));
	let (a, b) = (&d.layers[to], &d.layers[from]);
	let mut starts: Vec<i32> = a.frames.iter().chain(&b.frames).map(|f| f.frame).collect();
	starts.sort_unstable();
	starts.dedup();
	let at = |l: &DrawingLayer, f: i32| l.frames.partition_point(|x| x.frame <= f).checked_sub(1);
	let mut place = vec![None; a.frames.len()];
	let frames: Vec<DrawingFrame> = starts
		.iter()
		.enumerate()
		.map(|(n, f)| {
			let (i, j) = (at(a, *f), at(b, *f));
			let mut out = i.map(|i| a.frames[i].clone()).unwrap_or_default();
			if let Some(i) = i
				&& a.frames[i].frame == *f
			{
				place[i] = Some(n);
			}
			if let Some(j) = j {
				out.strokes.extend(carried(&c, b, a, &b.frames[j].strokes));
			}
			DrawingFrame { frame: *f, ..out }
		})
		.collect();
	let (name, gone) = (a.name.clone(), b.name.clone());
	let d = s.doc.drawings.get_mut(id).unwrap();
	d.layers[to].frames = frames;
	d.layers.remove(from);
	for l in &mut d.layers {
		l.masks.retain(|m| *m != gone);
	}
	d.active_layer = name.clone();
	keys::reordered(&mut s.doc, id, &name, &place);
}

fn add_item(s: &mut Session, a: AddItem, effect: bool) -> Result<Json> {
	let (_, id, v) = a.which.find(s)?;
	let kind = if effect || a.kind.starts_with("draw_") { a.kind.clone() } else { format!("draw_{}", a.kind) };
	let dk = if effect { DefKind::Effect } else { DefKind::Modifier };
	let def = defs::def(dk, &kind).filter(|d| effect || modify::known(&d.id)).ok_or_else(|| {
		let l: Vec<String> = defs::list(dk).iter().filter(|d| effect || modify::known(&d.id)).map(|d| d.id.clone()).collect();
		anyhow!("no {} '{}'; there are {}", if effect { "effect" } else { "drawing modifier" }, a.kind, l.join(", "))
	})?;
	let params = fill(&s.doc, &def, &a.params)?;
	let mut out = Vec::new();
	for i in v {
		let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[i];
		let list = if effect { &mut l.effects } else { &mut l.modifiers };
		let name = unique(if a.name.is_empty() { &def.label } else { &a.name }, list.iter().map(|m| m.name.as_str()));
		list.push(Modifier { name: name.clone(), kind: kind.clone(), params: params.clone(), ..Default::default() });
		out.push(json!({ "layer": l.name, "name": name }));
	}
	Ok(json!({ "added": out }))
}
fn toggle(s: &mut Session, a: &Toggle, f: fn(&mut DrawingLayer) -> &mut bool) -> Result<Json> {
	let (_, id, v) = a.which.find(s)?;
	let d = s.doc.drawings.get_mut(id).unwrap();
	let on = a.on.unwrap_or(!*f(&mut d.layers[v[0]]));
	for i in &v {
		*f(&mut d.layers[*i]) = on;
	}
	Ok(json!({ "layers": names(d, &v), "on": on }))
}

pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("layer.add", "Add Layer", "Add a layer or a group above the active layer and make it the active one.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let i = add_layer(d, if !a.name.is_empty() { &a.name } else if a.group { "Group" } else { "Layer" });
		d.layers[i].group = a.group;
		if let Some(p) = &a.parent {
			if !p.is_empty() && !d.layer(p).is_some_and(|l| l.group) {
				bail!("'{p}' is not a group layer");
			}
			d.layers[i].parent = p.clone();
		}
		if a.bottom {
			let l = d.layers.remove(i);
			d.layers.insert(0, l);
		}
		Ok(json!({ "name": d.active_layer }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Layers, _, _>("layer.delete", "Delete Layer", "Delete layers with everything in them; groups take their layers along.", |s, a| {
		let (_, id, v) = a.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let v = family(d, &v);
		let gone = names(d, &v);
		let near = v[0].min(d.layers.len() - v.len());
		d.layers.retain(|l| !gone.contains(&l.name));
		for l in &mut d.layers {
			l.masks.retain(|m| !gone.contains(m));
		}
		d.active_layer = d.layers.get(near).or(d.layers.last()).map(|l| l.name.clone()).unwrap_or_default();
		Ok(json!({ "deleted": gone, "active": d.active_layer }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Copy, _, _>("layer.duplicate", "Duplicate Layer", "Copy layers with their drawings, effects and animation.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let v = family(d, &v);
		let mut names = Vec::new();
		let mut copies = Vec::new();
		for i in &v {
			let mut l = d.layers[*i].clone();
			let new = unique(&l.name, d.layers.iter().map(|l| l.name.as_str()).chain(names.iter().map(|n: &(String, String)| n.1.as_str())));
			names.push((l.name.clone(), new.clone()));
			l.name = new;
			if a.empty {
				l.frames.iter_mut().for_each(|f| f.strokes = Default::default());
			}
			copies.push(l);
		}
		for l in &mut copies {
			if let Some(n) = names.iter().find(|n| n.0 == l.parent) {
				l.parent = n.1.clone();
			}
			for m in &mut l.masks {
				if let Some(n) = names.iter().find(|n| n.0 == *m) {
					*m = n.1.clone();
				}
			}
		}
		let at = v[v.len() - 1] + 1;
		d.active_layer = copies[copies.len() - 1].name.clone();
		d.layers.splice(at..at, copies);
		for (old, new) in &names {
			keys::copied(&mut s.doc, id, &keys::layer(old), &keys::layer(new));
		}
		Ok(json!({ "names": names.iter().map(|n| &n.1).collect::<Vec<_>>() }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Layers, _, _>("layer.merge_down", "Merge Down", "Put a layer into the one below it. Several layers become one. Blend modes, masks and effects of the upper ones are lost.", |s, a| {
		let (_, id, v) = a.find(s)?;
		let d = s.doc.drawings.get(id).unwrap();
		let v: Vec<usize> = family(d, &v).into_iter().filter(|i| !d.layers[*i].group).collect();
		let (base, rest) = if v.len() > 1 {
			(v[0], v[1..].to_vec())
		} else {
			let i = *v.first().ok_or_else(|| anyhow!("the group is empty"))?;
			let below = (0..i).rev().find(|j| !d.layers[*j].group && d.layers[*j].parent == d.layers[i].parent).ok_or_else(|| anyhow!("there is no layer below '{}'", d.layers[i].name))?;
			(below, vec![i])
		};
		for i in v.iter().chain([&base]) {
			writable(d, &d.layers[*i].name)?;
		}
		for (n, i) in rest.iter().enumerate() {
			merge(s, id, base, i - n);
		}
		let l = &s.doc.drawings.get(id).unwrap().layers[base];
		Ok(json!({ "name": l.name, "frames": l.frames.len() }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Move, _, _>("layer.move", "Move Layer", "Change the order of layers, or put them into a group.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		if !a.parent.is_empty() {
			let p = if a.parent == "-" { String::new() } else { a.parent.clone() };
			if !p.is_empty() {
				let g = d.layer_index(&p).filter(|i| d.layers[*i].group).ok_or_else(|| anyhow!("'{p}' is not a group layer"))?;
				if family(d, &v).contains(&g) {
					bail!("a group cannot go into itself");
				}
			}
			v.iter().for_each(|i| d.layers[*i].parent = p.clone());
		}
		let moved = names(d, &v);
		let anchor = if !a.above.is_empty() { Some((layer_of(d, &a.above)?, true)) } else if !a.below.is_empty() { Some((layer_of(d, &a.below)?, false)) } else { None };
		if let Some((i, above)) = anchor {
			if v.contains(&i) {
				bail!("a layer cannot be moved next to itself");
			}
			let name = d.layers[i].name.clone();
			let (parent, taken): (_, Vec<DrawingLayer>) = (d.layers[i].parent.clone(), v.iter().map(|i| d.layers[*i].clone()).collect());
			d.layers.retain(|l| !moved.contains(&l.name));
			let at = d.layer_index(&name).unwrap() + above as usize;
			d.layers.splice(at..at, taken.into_iter().map(|l| DrawingLayer { parent: if a.parent.is_empty() { parent.clone() } else { l.parent.clone() }, ..l }));
		} else if a.by != 0 {
			let n = d.layers.len();
			for _ in 0..a.by.unsigned_abs() {
				let at: Vec<usize> = (0..n).filter(|i| moved.contains(&d.layers[*i].name)).collect();
				if a.by > 0 && at[at.len() - 1] + 1 < n {
					at.iter().rev().for_each(|i| d.layers.swap(*i, i + 1));
				} else if a.by < 0 && at[0] > 0 {
					at.iter().for_each(|i| d.layers.swap(*i, i - 1));
				}
			}
		}
		Ok(json!({ "order": d.layers.iter().map(|l| &l.name).collect::<Vec<_>>() }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Named, _, _>("layer.group", "Group Layers", "Put layers into a new group, which can fade, move and blend as one.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let name = unique(if a.name.is_empty() { "Group" } else { &a.name }, d.layers.iter().map(|l| l.name.as_str()));
		let inside = names(d, &v);
		// those already in a chosen group stay in it
		let parent = d.layers[v[0]].parent.clone();
		for i in &v {
			if !inside.contains(&d.layers[*i].parent) {
				d.layers[*i].parent = name.clone();
			}
		}
		let at = v[v.len() - 1] + 1;
		d.layers.insert(at, DrawingLayer { name: name.clone(), group: true, parent, ..Default::default() });
		d.active_layer = name.clone();
		Ok(json!({ "name": name, "layers": inside }))
	})
	.keys(&["drawing:Ctrl+G"])
	.menu("Layer")
	.poll(has_drawing);
	r.add::<Layers, _, _>("layer.ungroup", "Ungroup Layers", "Dissolve groups; their layers stay where they are.", |s, a| {
		let (_, id, v) = a.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let groups: Vec<(String, String)> = v.iter().map(|i| &d.layers[*i]).map(|l| if l.group { (l.name.clone(), l.parent.clone()) } else { (l.parent.clone(), d.layer(&l.parent).map(|p| p.parent.clone()).unwrap_or_default()) }).filter(|g| !g.0.is_empty()).collect();
		if groups.is_empty() {
			bail!("choose a group, or a layer in one");
		}
		for (g, up) in &groups {
			d.layers.iter_mut().filter(|l| l.parent == *g).for_each(|l| l.parent = up.clone());
			d.layers.retain(|l| l.name != *g);
		}
		if d.layer(&d.active_layer).is_none() {
			d.active_layer = d.layers.last().map(|l| l.name.clone()).unwrap_or_default();
		}
		Ok(json!({ "dissolved": groups.iter().map(|g| &g.0).collect::<Vec<_>>() }))
	})
	.menu("Layer")
	.poll(has_drawing);
	r.add::<Named, _, _>("layer.rename", "Rename Layer", "Give a layer another name; masks, groups and animation follow.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		if a.name.is_empty() {
			bail!("give the new name");
		}
		let names: Vec<String> = v.into_iter().map(|i| rename(s, id, i, &a.name)).collect();
		Ok(json!({ "names": names }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Set, _, _>("layer.set", "Layer Settings", "Opacity, blending, tint and placement of layers.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let blend = if a.blend.is_empty() { None } else { Some(choice::<BlendMode>("blend", &a.blend)?) };
		let tint = a.tint.as_ref().map(|c| c.get()).transpose()?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		for i in &v {
			let l = &mut d.layers[*i];
			l.visible = a.visible.unwrap_or(l.visible);
			l.locked = a.locked.unwrap_or(l.locked);
			l.solo = a.solo.unwrap_or(l.solo);
			l.opacity = a.opacity.unwrap_or(l.opacity).clamp(0.0, 1.0);
			l.blend = blend.unwrap_or(l.blend);
			if let Some(c) = tint {
				l.tint = c.map_or(Vec3::ZERO, |c| c.truncate());
				l.tint_factor = c.map_or(0.0, |_| if l.tint_factor > 0.0 { l.tint_factor } else { 1.0 });
			}
			l.tint_factor = a.tint_factor.unwrap_or(l.tint_factor).clamp(0.0, 1.0);
			l.location = a.location.map_or(l.location, Vec3::from);
			l.rotation = a.rotation.map_or(l.rotation, |r| Vec3::from(r) * std::f32::consts::PI / 180.0);
			l.scale = a.scale.map_or(l.scale, Vec3::from);
			l.pivot = a.pivot.map_or(l.pivot, Vec3::from);
		}
		Ok(json!({ "layers": names(d, &v) }))
	})
	.menu("Layer")
	.drag(Drag::Factor("opacity"))
	.poll(has_drawing);
	r.add::<Toggle, _, _>("layer.hide", "Show or Hide Layer", "Switch layers on or off.", |s, a| toggle(s, &a, |l| &mut l.visible)).keys(&["drawing:H"]).menu("Layer").poll(has_drawing);
	r.add::<Toggle, _, _>("layer.lock", "Lock Layer", "Protect layers from changes.", |s, a| toggle(s, &a, |l| &mut l.locked)).menu("Layer").poll(has_drawing);
	r.add::<Toggle, _, _>("layer.solo", "Solo Layer", "Show only layers that are soloed.", |s, a| toggle(s, &a, |l| &mut l.solo)).keys(&["drawing:Shift+H"]).menu("Layer").poll(has_drawing);
	r.add::<Layers, _, _>("layer.activate", "Activate Layer", "Choose the layer that drawing goes into.", |s, a| {
		let (_, id, v) = a.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		d.active_layer = d.layers[v[0]].name.clone();
		Ok(json!({ "active": d.active_layer }))
	})
	.poll(has_drawing);

	r.add::<Mask, _, _>("layer.mask", "Mask Layer", "Let layers show only where other layers are painted.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let by = if !a.by.is_empty() || a.remove { a.by.clone() } else { vec![d.layers[v[0].checked_sub(1).ok_or_else(|| anyhow!("there is no layer below to mask with; name one in `by`"))?].name.clone()] };
		for b in &by {
			let i = layer_of(d, b)?;
			if v.contains(&i) {
				bail!("a layer cannot mask itself");
			}
			if !a.remove {
				d.layers[i].mask_only = a.mask_only.unwrap_or(true);
			}
		}
		for i in &v {
			let l = &mut d.layers[*i];
			if a.remove {
				l.masks.retain(|m| !by.is_empty() && !by.contains(m));
			} else {
				by.iter().for_each(|b| if !l.masks.contains(b) { l.masks.push(b.clone()) });
			}
			l.invert_mask = a.invert.unwrap_or(l.invert_mask);
			l.mask_luma = a.luma.unwrap_or(l.mask_luma);
		}
		if a.remove {
			// masks nobody uses show again
			let used: Vec<String> = d.layers.iter().flat_map(|l| l.masks.clone()).collect();
			d.layers.iter_mut().filter(|l| l.mask_only && !used.contains(&l.name)).for_each(|l| l.mask_only = false);
		}
		Ok(json!({ "layers": names(d, &v), "masks": d.layers[v[0]].masks }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<Depth, _, _>("layer.set_depth", "Layer Depth", "Put layers at a distance from each other for parallax when the camera moves. They keep their size in the picture.", |s, a| {
		let (o, id, v) = a.which.find(s)?;
		let world = s.doc.world_matrix(o);
		let cam = s.doc.active_scene().camera;
		let eye = s.doc.objects.get(cam).and_then(|c| c.data_id::<Camera>()).and_then(|c| s.doc.cameras.get(c)).map(|c| c.kind != CameraKind::Orthographic).unwrap_or(false).then(|| world.inverse().transform_point3(s.doc.world_matrix(cam).w_axis.truncate()));
		let keep = a.keep_size.unwrap_or(true);
		let d = s.doc.drawings.get_mut(id).unwrap();
		let n = v.len();
		for (k, i) in v.iter().enumerate() {
			let l = &mut d.layers[*i];
			let new = a.depth + (n - 1 - k) as f32 * a.step;
			if keep && let Some(e) = eye.filter(|e| e.z + l.depth.min(new) > 1e-4) {
				let f = (e.z + new) / (e.z + l.depth);
				let c = Vec3::new(e.x, e.y, 0.0);
				let at = c + (l.location + l.pivot - c) * f - l.pivot;
				l.location = at.truncate().extend(l.location.z);
				l.scale *= Vec3::new(f, f, 1.0);
			}
			l.depth = new;
		}
		Ok(json!({ "layers": v.iter().map(|i| json!({ "name": d.layers[*i].name, "depth": round(d.layers[*i].depth), "scale": round(d.layers[*i].scale.x) })).collect::<Vec<_>>() }))
	})
	.menu("Layer")
	.drag(Drag::Length("depth"))
	.poll(has_drawing);

	r.add::<CameraMove, _, _>("layer.camera_move", "Multiplane Camera Move", "Key a camera move past layers at different depths: truck, pedestal, dolly or zoom.", |s, a| {
		let cam = if a.camera.is_empty() { Some(s.doc.active_scene().camera).filter(|c| s.doc.objects.get(*c).is_some()).ok_or_else(|| anyhow!("the scene has no camera"))? } else { s.object(&a.camera)? };
		let start = a.start.unwrap_or(now(s));
		let end = start + a.duration.unwrap_or(48.0).max(1.0);
		let ease = if a.ease.is_empty() { "smooth" } else if tween::CURVES.contains(&a.ease.as_str()) { &a.ease } else { bail!("ease: '{}' is not one of {}", a.ease, tween::CURVES.join(", ")) };
		let x = s.doc.objects.get(cam).unwrap();
		let axis = match a.kind.as_str() {
			"" | "truck" => Vec3::X,
			"pedestal" => Vec3::Y,
			"dolly" => Vec3::NEG_Z,
			"zoom" => {
				let c = x.data_id::<Camera>().ok_or_else(|| anyhow!("'{}' is not a camera", x.name))?;
				let l = s.doc.cameras.get(c).unwrap().lens;
				keys::set(&mut s.doc, c, "lens", &[(start, l as f64, ease), (end, (l + a.amount).max(1.0) as f64, ease)]);
				return Ok(json!({ "start": start, "end": end }));
			}
			k => bail!("kind: '{k}' is not one of truck, pedestal, dolly, zoom"),
		};
		let (from, d) = (x.location, x.rotation() * axis * a.amount);
		keys::set_value(&mut s.doc, cam, "location", &[(start, Value::Vec3(from), ease), (end, Value::Vec3(from + d), ease)]);
		Ok(json!({ "start": start, "end": end }))
	})
	.menu("Layer");

	r.add::<Follow, _, _>("layer.follow", "Layer Follows Object", "Tie layers to an object or a bone.", |s, a| {
		let (o, id, v) = a.which.find(s)?;
		let t = if a.target.is_empty() { Id::NONE } else { s.object(&a.target)? };
		if t == o {
			bail!("a drawing cannot follow itself");
		}
		let d = s.doc.drawings.get_mut(id).unwrap();
		v.iter().for_each(|i| (d.layers[*i].follow, d.layers[*i].follow_bone) = (t, a.bone.clone()));
		Ok(json!({ "layers": names(d, &v) }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<AddItem, _, _>("layer.add_effect", "Add Layer Effect", "Blur, glow, shadow, outline, distortion, colour or a wipe on the painted layer.", |s, a| add_item(s, a, true)).menu("Layer").poll(has_drawing);
	r.add::<AddItem, _, _>("layer.add_modifier", "Add Stroke Modifier", "A modifier for the strokes of a layer: noise, build, mirror, armature, animator ... For the whole drawing use modifier.add on the object.", |s, a| add_item(s, a, false)).menu("Layer").poll(has_drawing);
	r.add::<Item, _, _>("layer.remove_item", "Remove Effect or Modifier", "Take an effect or modifier off a layer, by name.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let mut n = 0;
		for i in &v {
			let l = &mut d.layers[*i];
			let before = l.effects.len() + l.modifiers.len();
			l.effects.retain(|m| m.name != a.name);
			l.modifiers.retain(|m| m.name != a.name);
			n += before - l.effects.len() - l.modifiers.len();
		}
		if n == 0 {
			bail!("the layer has no effect or modifier '{}'", a.name);
		}
		Ok(json!({ "removed": n }))
	})
	.menu("Layer")
	.poll(has_drawing);
	r.add::<Item, _, _>("layer.move_item", "Move Effect or Modifier", "Change the place of an effect or modifier in its list.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let l = &mut d.layers[v[0]];
		for list in [&mut l.effects, &mut l.modifiers] {
			if let Some(i) = list.iter().position(|m| m.name == a.name) {
				let m = list.remove(i);
				let at = a.index.min(list.len());
				list.insert(at, m);
				return Ok(json!({ "index": at }));
			}
		}
		bail!("the layer '{}' has no effect or modifier '{}'", l.name, a.name)
	})
	.poll(has_drawing);

	r.add::<Time, _, _>("layer.time", "Layer Time", "Shift, stretch, loop or freely retime the drawings of a layer.", |s, a| {
		let (_, id, v) = a.which.find(s)?;
		let repeat = if a.repeat.is_empty() { None } else { Some(choice::<LoopMode>("repeat", &a.repeat)?) };
		if let Some([x, y]) = a.range
			&& y <= x
		{
			bail!("the end of the range must come after its start");
		}
		let d = s.doc.drawings.get_mut(id).unwrap();
		for i in &v {
			let l = &mut d.layers[*i];
			l.time_offset = a.offset.unwrap_or(l.time_offset);
			l.time_scale = a.speed.unwrap_or(l.time_scale);
			l.time_loop = repeat.unwrap_or(l.time_loop);
			if let Some([x, y]) = a.range {
				(l.loop_start, l.loop_end) = (x, y);
			}
			l.use_time |= !a.remap.is_empty();
		}
		let v = names(d, &v);
		if !a.remap.is_empty() {
			let ease = if a.ease.is_empty() { "linear" } else { a.ease.as_str() };
			let k: Vec<_> = a.remap.iter().map(|p| (p[0], p[1], ease)).collect();
			for n in &v {
				keys::set(&mut s.doc, id, &format!("{}/time", keys::layer(n)), &k);
			}
		}
		Ok(json!({ "layers": v }))
	})
	.menu("Layer")
	.poll(has_drawing);

	r.add::<LipSync, _, _>("layer.lip_sync", "Lip Sync", "Switch the drawings of a layer from a list of mouth shapes by time, such as Rhubarb or Papagayo write.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let scene = s.doc.active_scene();
		let (fps, start) = (scene.fps, a.start.unwrap_or(scene.frame_start as f64));
		let mut frames = a.frames;
		let mut list = a.cues.clone();
		for l in a.text.lines().map(str::trim).filter(|l| !l.is_empty()) {
			if l.starts_with("MohoSwitch") {
				frames = true;
				continue;
			}
			let (t, n) = l.split_once(|c: char| c.is_whitespace() || c == ',').ok_or_else(|| anyhow!("'{l}' is not `time name`"))?;
			list.push((t.parse().map_err(|_| anyhow!("'{t}' is not a time"))?, n.trim().to_string()));
		}
		if list.is_empty() {
			bail!("give cues or text");
		}
		let d = s.doc.drawings.get_mut(id).unwrap();
		let li = writable(d, &a.layer)?;
		let l = &mut d.layers[li];
		let mut missing = Vec::new();
		let mut cues: Vec<Cue> = list
			.into_iter()
			.map(|(t, n)| {
				let name = a.map.get(&n).cloned().unwrap_or(n);
				if !l.frames.iter().any(|f| f.name == name) && !missing.contains(&name) {
					missing.push(name.clone());
				}
				Cue { frame: (if frames { start - 1.0 + t } else { start + t * fps }) as f32, name }
			})
			.collect();
		if a.append {
			cues.append(&mut l.cues);
		}
		cues.sort_by(|a, b| a.frame.total_cmp(&b.frame));
		let n = cues.len();
		l.cues = cues;
		Ok(json!({ "layer": l.name, "cues": n, "missing_drawings": missing }))
	})
	.menu("Layer")
	.poll(has_drawing);
}
