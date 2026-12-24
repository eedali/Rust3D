//! Keyframes and F-curves.
use super::at_frame;
use crate::bones::rig_of;
use crate::keys::{self, Found, How, Pick, Slot};
use crate::{constraint, solve};
use anyhow::{Result, anyhow, bail};
use glam::Vec3;
use r3d_anim::edit::{self, Slide};
use r3d_anim::{Plan, curve, nla};
use r3d_core::defs::{self, DefKind};
use r3d_core::reflect::split;
use r3d_core::*;
use r3d_eval::World;
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

params! {
	InsertKey {
		/// Properties by path: `objects/Cube/location`, `objects/Cube/location/2`, `objects/Rig/pose/arm.L/rotation_quaternion`, `materials/Steel/nodes/Metal/inputs/Roughness`, `scene/grade/exposure`. `*` stands for anything
		paths: Vec<String>,
		/// Keying set for the objects or bones when no paths are given: location, rotation, scale, loc_rot, loc_scale, rot_scale, loc_rot_scale, visual_loc_rot_scale and the other visual ones, available, whole_character, bendy, shape_keys, or one of your own. Default: the active keying set, else loc_rot_scale
		set: String,
		/// Objects by name. Default: the selection
		objects: Vec<String>,
		/// Bones of the armature object by name; `*` stands for anything. Default in pose mode: the selected ones
		bones: Vec<String>,
		/// Timeline frame. Default: the present one
		frame: Option<f64>,
		/// Value for the key (a number, or a list for a vector). Default: what the property is now
		value: Option<Json>,
		/// Interpolation to the next key. Default: that of the key before, else bezier
		interp: Option<Interp>,
		/// Easing of sine, quad, bounce and the like
		easing: Option<Easing>,
		/// Handles of the new keys
		handles: Option<HandleType>,
		/// Kind of key: how it is drawn, and what breakdown tools treat as a pose
		kind: Option<KeyKind>,
		/// Leave out keys that would not change the curve
		only_needed: bool,
		/// Only on properties that have a curve already
		only_available: bool,
	}
	Keyed {
		/// Properties by path. Default: by keying set
		paths: Vec<String>,
		/// Keying set. Default: available
		set: String = "available".into(),
		/// Objects by name. Default: the selection
		objects: Vec<String>,
		/// Bones by name. Default in pose mode: the selected ones
		bones: Vec<String>,
		/// Timeline frame. Default: the present one
		frame: Option<f64>,
	}
	AutoKey {
		/// Keying set that was transformed: location, rotation, scale or loc_rot_scale
		set: String = "loc_rot_scale".into(),
		/// Objects by name. Default: the selection
		objects: Vec<String>,
		/// Bones by name. Default in pose mode: the selected ones
		bones: Vec<String>,
	}
	KeyingSet {
		/// Name of the set
		name: String,
		/// Its properties: full paths, or paths below each selected object or bone such as `location` or `props/smile`. Empty removes the set
		paths: Vec<String>,
		/// Make it the one `anim.insert_key` uses by default
		active: bool = true,
	}
	ListArg {
		/// Only paths that fit; `*` stands for anything
		filter: String,
		/// Also list drivers
		drivers: bool = true,
	}
	Evaluate {
		/// Property paths; vectors give lists
		paths: Vec<String>,
		/// First frame. Default: the present one
		from: Option<f64>,
		/// Last frame. Default: the first
		to: Option<f64>,
		/// Frames from one sample to the next
		step: f64 = 1.0,
	}
	Only {
		#[serde(flatten)]
		pick: Pick,
	}
	SelectKeys {
		#[serde(flatten)]
		pick: Pick,
		/// set | add | remove | toggle | invert | all | none
		mode: String = "set".into(),
		/// Lowest value, for a box in the graph editor
		low: Option<f64>,
		/// Highest value
		high: Option<f64>,
		/// Select the curves too
		curves: bool = true,
		/// Grow the selection to the neighbours by this many keys (negative shrinks)
		more: i32,
		/// Handles without their keys: left | right | both
		handles: String,
		/// Single keys: path of the curve and their timeline frames
		points: BTreeMap<String, Vec<f64>>,
	}
	SetInterp {
		#[serde(flatten)]
		pick: Pick,
		/// Interpolation from each key to the next
		interp: Interp = Interp::Bezier,
		/// Easing, for the kinds that have one
		easing: Option<Easing>,
	}
	SetEasing {
		#[serde(flatten)]
		pick: Pick,
		/// auto | ease_in | ease_out | ease_in_out
		easing: Easing,
	}
	SetHandles {
		#[serde(flatten)]
		pick: Pick,
		/// free | aligned | vector | auto | auto_clamped
		handles: HandleType = HandleType::AutoClamped,
	}
	SetExtrapolation {
		#[serde(flatten)]
		pick: Pick,
		/// constant | linear | cyclic | cyclic_offset | clear_cyclic
		extrapolation: String = "constant".into(),
	}
	SetKind {
		#[serde(flatten)]
		pick: Pick,
		/// keyframe | breakdown | extreme | jitter | moving_hold | generated
		kind: KeyKind,
	}
	SetKey {
		/// Curve: path of one number, such as `objects/Cube/location/0`
		path: String,
		/// Timeline frame of the key
		frame: f64,
		/// New frame
		to: Option<f64>,
		/// New value
		value: Option<f64>,
		/// Left handle from the key: frames (negative) and value. Makes the handle free
		left: Option<[f64; 2]>,
		/// Right handle from the key: frames and value. Makes the handle free
		right: Option<[f64; 2]>,
		/// Overshoot of the back easing
		back: Option<f32>,
		/// Height of the elastic easing
		amplitude: Option<f32>,
		/// Length of one swing of the elastic easing
		period: Option<f32>,
	}
	MoveKeys {
		#[serde(flatten)]
		pick: Pick,
		/// Move by this many frames
		frames: f64,
		/// Move by this value
		value: f64,
		/// `value` is a share of half the height of each curve, as in the normalized graph editor
		normalized: bool,
		/// Land on whole frames
		snap: bool,
		/// Copy the keys first and move the copies
		copy: bool,
	}
	ScaleKeys {
		#[serde(flatten)]
		pick: Pick,
		/// Scale in time
		time: f64 = 1.0,
		/// Scale of the values
		value: f64 = 1.0,
		/// Frame that stays in place. Default: the present one
		pivot: Option<f64>,
		/// Value that stays in place
		pivot_value: f64,
		/// `pivot_value` runs from -1 at the bottom of each curve to 1 at its top
		normalized: bool,
		/// Land on whole frames
		snap: bool,
	}
	PasteKeys {
		/// Curves that get the keys, by path. Default: the ones they were copied from, or the same ones on the selected objects or bones
		paths: Vec<String>,
		/// Frame the first copied key lands on. Default: the present one
		frame: Option<f64>,
		/// At the frames they were copied from
		same_frames: bool,
		/// mix (over what is there) | replace_range | replace_all
		mode: String = "mix".into(),
		/// Added to the values: none | start (the first key joins the curve) | cursor (values relative to the curve at the paste frame)
		value: String = "none".into(),
		/// Swap left and right bones and turn the pose round
		flipped: bool,
	}
	MirrorKeys {
		#[serde(flatten)]
		pick: Pick,
		/// frame (about a frame) | value (about a value) | marker (about the selected marker)
		by: String = "frame".into(),
		/// Frame or value to mirror about. Default: the present frame, value 0
		at: Option<f64>,
	}
	SnapKeys {
		#[serde(flatten)]
		pick: Pick,
		/// frame (nearest whole) | current (the present frame) | second | marker (nearest) | value (all to the value below) | flat (handles level)
		snap: String = "frame".into(),
		/// Value for `value`
		value: f64,
	}
	SampleKeys {
		#[serde(flatten)]
		pick: Pick,
		/// Frames from key to key
		step: f64 = 1.0,
	}
	Bake {
		/// Objects by name. Default: the selection
		objects: Vec<String>,
		/// Bones by name. Default: the selected ones in pose mode, all for armatures otherwise
		bones: Vec<String>,
		/// First frame. Default: start of the scene
		from: Option<f64>,
		/// Last frame. Default: end of the scene
		to: Option<f64>,
		/// Frames from key to key
		step: f64 = 1.0,
		/// What is seen, constraints and parents included; off = the channels alone
		visual: bool = true,
		/// Channels: loc_rot_scale, loc_rot, location, rotation, scale
		set: String = "loc_rot_scale".into(),
		/// Remove the constraints afterwards
		clear_constraints: bool,
		/// Remove the parents afterwards, keeping the motion
		clear_parents: bool,
		/// Interpolation of the new keys
		interp: Interp = Interp::Linear,
		/// Remove keys that a straight line replaces
		clean: bool,
		/// Put the keys into an action of this name; the old one stays as it is
		action: String,
	}
	BakeCurves {
		#[serde(flatten)]
		pick: Pick,
		/// First frame. Default: of the scene
		start: Option<f64>,
		/// Last frame. Default: of the scene
		end: Option<f64>,
		/// Frames from sample to sample
		step: f64 = 1.0,
		/// Make keys instead of samples
		keys: bool = true,
		/// Remove the curve modifiers, whose effect is in the result
		remove_modifiers: bool = true,
	}
	Decimate {
		#[serde(flatten)]
		pick: Pick,
		/// Largest change of the curve, in units of the property
		error: f64 = 0.001,
		/// Keep this share of the keys instead (0 to 1)
		ratio: Option<f64>,
	}
	Smooth {
		#[serde(flatten)]
		pick: Pick,
		/// gaussian | butterworth
		method: String = "gaussian".into(),
		/// Width of the gaussian in frames
		sigma: f64 = 1.5,
		/// Butterworth: frequencies above this many hertz are removed
		cutoff: f64 = 3.0,
		/// Butterworth: how sharp the edge is
		order: u32 = 4,
		/// How much of the result to use
		factor: f64 = 1.0,
	}
	Clean {
		#[serde(flatten)]
		pick: Pick,
		/// Keys that change the curve by less than this go away
		threshold: f64 = 0.001,
		/// Also remove curves that never leave the default value
		curves: bool,
	}
	SlideArg {
		#[serde(flatten)]
		pick: Pick,
		/// breakdown | blend_to_neighbor | blend_to_default | ease | push_pull | shear | scale_average | blend_offset | time_offset
		op: Slide,
		/// 0 to 1 for breakdown, -1 to 1 for the blends, 0 up for push_pull and scale_average, frames for time_offset
		factor: f64 = 0.5,
	}
	Jump {
		/// next | previous | first | last
		to: String = "next".into(),
		/// Curves by path. Default: of the selection
		paths: Vec<String>,
	}
	AddModifier {
		#[serde(flatten)]
		pick: Pick,
		/// cycles | noise | generator | function | sine | envelope | limits | stepped
		kind: String,
		/// Parameters; see defs.list with kind fmodifier
		params: serde_json::Map<String, Json>,
		/// Share of the effect
		influence: f32 = 1.0,
	}
	RemoveModifier {
		#[serde(flatten)]
		pick: Pick,
		/// Name or kind. Empty = all
		name: String,
	}
	SetCurve {
		#[serde(flatten)]
		pick: Pick,
		/// The curve does nothing
		mute: Option<bool>,
		/// Its keys cannot be changed
		locked: Option<bool>,
		/// Not drawn in the graph editor
		hidden: Option<bool>,
		/// Selected in the editors
		select: Option<bool>,
		/// Group it is listed under
		group: Option<String>,
		/// linear | log (even zooms, even exposure changes)
		space: Option<CurveSpace>,
	}
	MotionPath {
		/// Objects by name. Default: the selection
		objects: Vec<String>,
		/// Bones by name. Default in pose mode: the selected ones
		bones: Vec<String>,
		/// First frame. Default: of the scene
		from: Option<f64>,
		/// Last frame. Default: of the scene
		to: Option<f64>,
		/// Frames from point to point
		step: f64 = 1.0,
		/// Follow the tail of bones instead of the head
		tails: bool,
		/// Points as the scene camera sees them now, so that the path lies on the picture
		camera_space: bool,
	}
	Retime {
		#[serde(flatten)]
		pick: Pick,
		/// Play this many times as fast
		speed: f64 = 1.0,
		/// Frame that stays in place. Default: start of the scene
		pivot: Option<f64>,
		/// Rate the keys were made for; with `to_fps` everything keeps its time in seconds
		from_fps: Option<f64>,
		/// New rate; also becomes the rate of the scene
		to_fps: Option<f64>,
		/// Bend time instead: pairs of old and new frame, sorted. Between them time runs evenly
		map: Vec<[f64; 2]>,
		/// Take markers and the frame range of the scene along
		scene: bool = true,
	}
	Rename {
		/// Text to look for in the paths of the curves
		from: String,
		/// What to put in its place
		to: String,
		/// Actions by name. Default: all
		actions: Vec<String>,
	}
	Marker {
		/// Name. Default: `F_` and the frame
		name: String,
		/// Frame. Default: the present one
		frame: Option<f64>,
	}
	MarkerSet {
		/// Marker by name, or `*` patterns. Default: the selected ones
		names: Vec<String>,
		/// Move by this many frames
		frames: f64,
		/// New name
		rename: String,
		/// Camera object that takes over at the marker; `-` for none
		camera: String,
		/// Select or not
		select: Option<bool>,
		/// Copy first and change the copy
		copy: bool,
	}
}

/// Keys that were copied: path, bone-side information comes from the path itself.
#[derive(Default)]
struct Copied {
	list: Vec<(Slot, String, Vec<Keyframe>)>,
	/// earliest timeline frame
	from: f64,
}

fn paths_or_set(s: &mut Session, paths: &[String], set: &str, objects: &[String], bones: &[String]) -> Result<Vec<(Slot, Option<f64>)>> {
	if !paths.is_empty() {
		let mut l = Vec::new();
		for p in paths {
			l.extend(keys::slots(&s.doc, p)?.into_iter().map(|s| (s, None)));
		}
		return Ok(l);
	}
	let who = keys::who(s, objects, bones)?;
	keys::set_slots(&s.doc, set, &who)
}
fn extra_text(s: &Session, k: &str) -> String {
	s.doc.active_scene().tools.extra.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}
fn insert(s: &mut Session, a: InsertKey) -> Result<Json> {
	let set = [a.set.clone(), extra_text(s, "keying_set"), "loc_rot_scale".into()].into_iter().find(|s| !s.is_empty()).unwrap();
	let l = paths_or_set(s, &a.paths, &set, &a.objects, &a.bones)?;
	if l.is_empty() {
		bail!("there is nothing to key");
	}
	let now = s.doc.active_scene().frame;
	let frame = a.frame.unwrap_or(now);
	keys::ensure_pose(&mut s.doc, &l.iter().map(|x| x.0.clone()).collect::<Vec<_>>());
	let mut vals: Vec<(Slot, f64)> = Vec::with_capacity(l.len());
	for (i, (slot, v)) in l.iter().enumerate() {
		let v = match &a.value {
			None => match v {
				Some(v) => *v,
				None => keys::value_of(&s.doc, slot).ok_or_else(|| anyhow!("{} is not a number", slot.path))?,
			},
			Some(Json::Array(x)) => {
				// a list is spread over the components of each path
				let k = slot.path.rsplit('/').next().and_then(|c| c.parse::<usize>().ok()).filter(|_| x.len() > 1).unwrap_or(i % x.len().max(1));
				x.get(k).and_then(Json::as_f64).ok_or_else(|| anyhow!("value: a list with a number for every component is needed"))?
			}
			Some(Json::Bool(b)) => *b as u8 as f64,
			Some(Json::String(t)) => {
				// a choice
				let p = split(&slot.path);
				match reflect::walk(s.doc.block(slot.of).unwrap(), &p)?.kind() {
					PropKind::Enum(o) => o.iter().position(|x| x.0 == *t).ok_or_else(|| anyhow!("value: '{t}' is not one of {}", o.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")))? as f64,
					_ => bail!("value: a number is needed"),
				}
			}
			Some(v) => v.as_f64().ok_or_else(|| anyhow!("value: a number is needed"))?,
		};
		vals.push((slot.clone(), v));
	}
	if a.value.is_some() && frame == now {
		keys::write(&mut s.doc, &vals);
	}
	let how = How { frame, interp: a.interp, easing: a.easing, handles: a.handles, kind: a.kind, needed: a.only_needed, available: a.only_available, replace: false };
	let (keys, _) = keys::put(&mut s.doc, &vals, &how)?;
	let mut paths: Vec<String> = Vec::new();
	for (slot, _) in &vals {
		let p = keys::full(&s.doc, slot.of, slot.path.rsplit_once('/').filter(|x| x.1.parse::<u8>().is_ok()).map_or(slot.path.as_str(), |x| x.0));
		if paths.last() != Some(&p) && paths.len() < 200 {
			paths.push(p);
		}
	}
	Ok(json!({ "keys": keys, "frame": frame, "paths": paths }))
}
/// Drop curves without keys, and actions without curves that nobody else uses.
fn tidy(doc: &mut Document, l: &[Found]) {
	let mut seen: Vec<Id<Action>> = Vec::new();
	for f in l {
		if !seen.contains(&f.action) {
			seen.push(f.action);
			if let Some(a) = doc.actions.get_mut(f.action) {
				a.curves.retain(|c| !c.keys.is_empty() || c.samples.is_some() || !c.modifiers.is_empty());
			}
		}
	}
}
fn done(s: &mut Session, l: &[Found], r: Json) -> Result<Json> {
	keys::refresh_curves(&mut s.doc, l);
	Ok(r)
}
/// The same after curves were taken out, when their numbers no longer hold.
fn done_all(s: &mut Session, l: &[Found], r: Json) -> Result<Json> {
	keys::refresh(&mut s.doc, l.iter().map(|f| f.of));
	Ok(r)
}
/// Every command below that only needs keys and one function on their curve.
fn on_keys(s: &mut Session, p: &Pick, f: impl Fn(&Found, &mut FCurve) -> usize + Sync) -> Result<Json> {
	let l = keys::keys(s, p)?;
	let r = keys::change(s, &l, f);
	done(s, &l, r)
}
/// Move keys and keep them selected.
fn remap(c: &mut FCurve, picks: &[usize], f: impl FnMut(usize, &mut Keyframe)) -> usize {
	let n = picks.len();
	edit::rework(c, picks, f);
	n
}
fn marker_frames(s: &Session) -> Vec<f64> {
	s.doc.active_scene().markers.iter().map(|m| m.frame).collect()
}
fn curve_values(doc: &Document, paths: &[String], frames: &[f64]) -> Result<Vec<Json>> {
	// what is asked for, checked once at the present frame
	for p in paths {
		doc.prop(p).map(|_| ()).or_else(|e| keys::slots(doc, p).map(|_| ()).map_err(|_| e))?;
	}
	let plan = Plan::new(doc);
	let rows: Vec<Vec<Json>> = frames
		.par_iter()
		.map(|t| {
			let d = at_frame(&plan, doc, *t);
			paths.iter().map(|p| d.get_json(p).unwrap_or(Json::Null)).collect()
		})
		.collect();
	Ok((0..paths.len()).map(|i| Json::Array(rows.iter().map(|r| r[i].clone()).collect())).collect())
}
pub(super) fn frames(from: f64, to: f64, step: f64) -> Result<Vec<f64>> {
	let n = ((to - from) / step.max(1e-3)).floor();
	if !n.is_finite() || !(0.0..=1e6).contains(&n) {
		bail!("the range from {from} to {to} in steps of {step} cannot be sampled");
	}
	Ok((0..=n as i64).map(|i| from + i as f64 * step.max(1e-3)).collect())
}

fn paste(s: &mut Session, a: PasteKeys) -> Result<Json> {
	let Some(c) = s.ext_opt::<Copied>().filter(|c| !c.list.is_empty()) else { bail!("no keys were copied") };
	let from = c.from;
	let mut list = c.list.clone();
	if a.flipped {
		for (slot, path, keys) in &mut list {
			flip_curve(path, keys);
			slot.path = path.clone();
		}
	}
	let base = if a.same_frames { from } else { a.frame.unwrap_or(s.doc.active_scene().frame) };
	// where they go
	let mut goals: Vec<(Slot, usize)> = Vec::new();
	if !a.paths.is_empty() {
		let mut to = Vec::new();
		for p in &a.paths {
			to.extend(keys::slots(&s.doc, p)?);
		}
		for (i, t) in to.iter().enumerate() {
			let same = list.iter().position(|l| l.1 == t.path);
			let last = |p: &str| p.rsplit('/').next().unwrap_or("").to_string();
			let like = list.iter().position(|l| last(&l.1) == last(&t.path));
			goals.push((t.clone(), same.or(like).unwrap_or(i % list.len())));
		}
	} else {
		let own: Vec<DataRef> = { let mut v: Vec<DataRef> = list.iter().map(|l| l.0.of).collect(); v.dedup(); v };
		let sel = keys::shown(s);
		// one source on several other objects: each of them gets the keys
		let onto: Vec<DataRef> = if own.len() == 1 { sel.iter().map(|x| x.0).filter(|r| r.kind == own[0].kind && sel.iter().all(|x| x.0 != own[0])).collect() } else { Vec::new() };
		let bones: Vec<String> = sel.iter().flat_map(|x| x.1.clone().unwrap_or_default()).collect();
		let first = |p: &str| split(p).get(1).cloned().unwrap_or_default();
		let one_bone = s.mode == Mode::Pose && list.iter().all(|l| l.1.starts_with("pose/") && first(&l.1) == first(&list[0].1));
		for (i, l) in list.iter().enumerate() {
			let ofs = if onto.is_empty() { vec![l.0.of] } else { onto.clone() };
			for of in ofs {
				if one_bone && !bones.is_empty() && !a.flipped {
					for b in &bones {
						let mut p: Vec<String> = split(&l.1);
						p[1] = b.clone();
						goals.push((Slot { of, path: p.iter().map(|s| reflect::seg(s)).collect::<Vec<_>>().join("/") }, i));
					}
				} else {
					goals.push((Slot { of, path: l.1.clone() }, i));
				}
			}
		}
	}
	let mut n = 0;
	let mut touched = Vec::new();
	for (slot, i) in goals {
		if s.doc.block(slot.of).is_none() {
			continue;
		}
		let id = keys::own_action(&mut s.doc, slot.of)?;
		let anim = s.doc.anim(slot.of).unwrap().clone();
		let c = s.doc.actions.get_mut(id).unwrap().curve_mut(&slot.path);
		let src = &list[i].2;
		let at = |t: f64| nla::action_frame(&anim, t - from + base);
		let (lo, hi) = (src.iter().map(|k| at(k.frame)).fold(f64::MAX, f64::min), src.iter().map(|k| at(k.frame)).fold(f64::MIN, f64::max));
		let had = !c.keys.is_empty();
		let shift = match a.value.as_str() {
			"none" => 0.0,
			"start" if had => curve::eval(c, lo) - src[0].value,
			"cursor" if had => curve::eval(c, at(from)) - src[0].value,
			"start" | "cursor" => 0.0,
			v => bail!("value: '{v}' is not one of none, start, cursor"),
		};
		match a.mode.as_str() {
			"mix" => {}
			"replace_range" => c.keys.retain(|k| k.frame < lo - edit::SAME || k.frame > hi + edit::SAME),
			"replace_all" => c.keys.clear(),
			m => bail!("mode: '{m}' is not one of mix, replace_range, replace_all"),
		}
		c.keys.iter_mut().for_each(|k| k.selected = false);
		for k in src {
			let f = at(k.frame);
			let i = edit::insert(c, f, k.value + shift, None);
			c.keys[i] = Keyframe { frame: c.keys[i].frame, value: k.value + shift, selected: true, ..k.clone() };
			n += 1;
		}
		curve::update_handles(c);
		touched.push(slot.of);
	}
	keys::refresh(&mut s.doc, touched);
	Ok(json!({ "keys": n }))
}
/// The same motion on the other side: bones change their names, and what mirroring in the YZ plane turns round
/// changes its sign.
pub fn flip_curve(path: &mut String, keys: &mut [Keyframe]) {
	let mut p = split(path);
	if p.len() < 3 || p[0] != "pose" {
		return;
	}
	p[1] = crate::names::flip(&p[1]);
	let last = p.last().unwrap().as_str();
	let turn = matches!((p[2].as_str(), last), ("location", "0") | ("rotation_euler", "1" | "2") | ("rotation_quaternion", "1" | "2") | ("rotation_axis_angle", "1" | "2"));
	*path = p.iter().map(|s| reflect::seg(s)).collect::<Vec<_>>().join("/");
	if turn {
		for k in keys {
			(k.value, k.left_y, k.right_y) = (-k.value, -k.left_y, -k.right_y);
		}
	}
}

fn bake(s: &mut Session, a: Bake) -> Result<Json> {
	let sc = s.doc.active_scene();
	let list = frames(a.from.unwrap_or(sc.frame_start as f64), a.to.unwrap_or(sc.frame_end as f64), a.step)?;
	let mut who = keys::who(s, &a.objects, &a.bones)?;
	// an armature outside of pose mode: its bones are what moves
	if a.bones.is_empty() && s.mode != Mode::Pose {
		let more: Vec<_> = who.iter().filter(|w| w.bones.is_none()).filter_map(|w| { let b = keys::bone_names(&s.doc, w.object); (!b.is_empty()).then_some(keys::Who { object: w.object, bones: Some(b) }) }).collect();
		who.extend(more);
	}
	// everything at every frame, side by side
	let plan = Plan::new(&s.doc);
	let doc = &s.doc;
	let worlds: Vec<(Document, World)> = list
		.par_iter()
		.map(|t| {
			let d = at_frame(&plan, doc, *t);
			let w = World::new(&d);
			(d, w)
		})
		.collect();
	let mut out: Vec<(Slot, Vec<f64>)> = Vec::new();
	let on = |k: &str| a.set.contains(k);
	let (loc, rot, scale) = (on("loc"), on("rot"), on("scale"));
	if !(loc || rot || scale) {
		bail!("set: '{}' is not one of loc_rot_scale, loc_rot, location, rotation, scale", a.set);
	}
	let mut add = |of: DataRef, head: &str, m: RotationMode, rows: Vec<(Vec3, Vec<f32>, Vec3)>| {
		let mut col = |name: &str, n: usize, get: &dyn Fn(&(Vec3, Vec<f32>, Vec3), usize) -> f32| {
			for i in 0..n {
				out.push((Slot { of, path: format!("{head}{name}/{i}") }, rows.iter().map(|r| get(r, i) as f64).collect()));
			}
		};
		if loc {
			col("location", 3, &|r, i| r.0[i]);
		}
		if rot {
			let name = keys::rotation_name(m);
			col(name, if name == "rotation_euler" { 3 } else { 4 }, &|r, i| r.1[i]);
		}
		if scale {
			col("scale", 3, &|r, i| r.2[i]);
		}
	};
	for w in &who {
		let of = DataRef::from(w.object);
		let o = s.doc.objects.get(w.object).unwrap();
		let Some(bones) = &w.bones else {
			let mut last = PoseBone { rotation_mode: o.rotation_mode, rotation_euler: o.rotation_euler, rotation_quaternion: o.rotation_quaternion, rotation_axis_angle: o.rotation_axis_angle, ..Default::default() };
			let rows = worlds
				.iter()
				.map(|(d, x)| {
					let o = d.objects.get(w.object).unwrap();
					let up = if a.clear_parents { Default::default() } else { constraint::parent_space(x, o) };
					let m = if a.visual { up.inverse() * x.matrix(w.object) } else { o.basis() };
					// what the delta channels add is not part of the keys
					let mut q = Object { rotation_mode: o.rotation_mode, rotation_euler: last.rotation_euler, rotation_quaternion: last.rotation_quaternion, delta_location: o.delta_location, delta_rotation: o.delta_rotation, delta_scale: o.delta_scale, ..Default::default() };
					q.set_basis(m);
					q.rotation_euler = keys::near_euler(last.rotation_euler, q.rotation_euler, o.rotation_mode);
					(last.rotation_euler, last.rotation_quaternion) = (q.rotation_euler, q.rotation_quaternion);
					let r = match o.rotation_mode {
						RotationMode::Quaternion => q.rotation_quaternion.to_array().to_vec(),
						RotationMode::AxisAngle => q.rotation_axis_angle.to_array().to_vec(),
						_ => q.rotation_euler.to_array().to_vec(),
					};
					(q.location, r, q.scale)
				})
				.collect();
			add(of, "", o.rotation_mode, rows);
			continue;
		};
		let rig = rig_of(&s.doc, o.data_id::<Armature>().unwrap()).unwrap();
		for b in bones {
			let i = rig.bone(b).unwrap();
			let mut last = o.pose.get(b).cloned().unwrap_or_default();
			let rows = worlds
				.iter()
				.map(|(d, x)| {
					let m = if a.visual { solve::inverse(&rig, &x.poses[&w.object].bones, i, x.poses[&w.object].bones[i]) } else { d.objects.get(w.object).unwrap().pose.get(b).map(|p| p.matrix()).unwrap_or_default() };
					let r = keys::channels(&last, m);
					keys::set_channels(&mut last, m);
					r
				})
				.collect();
			add(of, &format!("pose/{}/", reflect::seg(b)), last.rotation_mode, rows);
		}
	}
	drop(worlds);
	keys::ensure_pose(&mut s.doc, &out.iter().map(|x| x.0.clone()).collect::<Vec<_>>());
	let mut fresh: Vec<DataRef> = Vec::new();
	let mut n = 0;
	for (slot, v) in &out {
		if !a.action.is_empty() && !fresh.contains(&slot.of) {
			let old = s.doc.anim(slot.of).and_then(|x| s.doc.actions.get(x.action)).cloned().unwrap_or_default();
			let id = s.doc.actions.add(Action { name: a.action.clone(), ..old });
			let x = s.doc.anim_mut(slot.of).unwrap();
			(x.action, x.tweak) = (id, None);
			fresh.push(slot.of);
		}
		let c = keys::lay(&mut s.doc, slot, &list, v, a.interp)?;
		if a.clean {
			let all: Vec<usize> = (0..c.keys.len()).collect();
			edit::clean(c, &all, 1e-5);
		}
		n += c.keys.len();
	}
	for w in &who {
		let o = s.doc.objects.get_mut(w.object).unwrap();
		if a.clear_constraints {
			match &w.bones {
				Some(l) => l.iter().for_each(|b| if let Some(p) = o.pose.get_mut(b) { p.constraints.clear() }),
				None => o.constraints.clear(),
			}
		}
		if a.clear_parents && w.bones.is_none() {
			(o.parent, o.parent_bone, o.parent_inverse) = (Id::NONE, String::new(), Default::default());
		}
	}
	keys::refresh(&mut s.doc, who.iter().map(|w| w.object.into()));
	Ok(json!({ "frames": list.len(), "curves": out.len(), "keys": n }))
}

/// Points along the way of objects and bones, one per frame, in world space.
pub fn motion_paths(doc: &Document, who: &[(Id<Object>, Option<String>)], list: &[f64], tails: bool) -> Vec<Vec<Vec3>> {
	let plan = Plan::new(doc);
	let rows: Vec<Vec<Vec3>> = list
		.par_iter()
		.map(|t| {
			let d = at_frame(&plan, doc, *t);
			let w = World::new(&d);
			who.iter()
				.map(|(o, b)| {
					let m = w.matrix(*o);
					let Some(b) = b else { return m.w_axis.truncate() };
					let p = w.poses.get(o).and_then(|p| p.get(b)).copied().unwrap_or_default();
					let y = if tails { d.objects.get(*o).and_then(|o| rig_of(&d, o.data_id()?)).and_then(|r| Some(r.length[r.bone(b)?])).unwrap_or(0.0) } else { 0.0 };
					(m * p).transform_point3(Vec3::Y * y)
				})
				.collect()
		})
		.collect();
	(0..who.len()).map(|i| rows.iter().map(|r| r[i]).collect()).collect()
}
fn motion_path(s: &mut Session, a: MotionPath) -> Result<Json> {
	let sc = s.doc.active_scene();
	let list = frames(a.from.unwrap_or(sc.frame_start as f64), a.to.unwrap_or(sc.frame_end as f64), a.step)?;
	let mut who = Vec::new();
	for w in keys::who(s, &a.objects, &a.bones)? {
		match w.bones {
			Some(b) => who.extend(b.into_iter().map(|b| (w.object, Some(b)))),
			None => who.push((w.object, None)),
		}
	}
	let mut paths = motion_paths(&s.doc, &who, &list, a.tails);
	if a.camera_space {
		let cam = s.doc.active_scene().camera;
		if s.doc.objects.get(cam).is_none() {
			bail!("the scene has no camera");
		}
		let way = motion_matrices(&s.doc, cam, &list);
		let now = World::new(&s.doc).matrix(cam);
		for p in &mut paths {
			p.iter_mut().zip(&way).for_each(|(p, c)| *p = (now * c.inverse()).transform_point3(*p));
		}
	}
	let out: serde_json::Map<String, Json> = who.iter().zip(paths).map(|((o, b), p)| { let n = &s.doc.objects.get(*o).unwrap().name; (b.as_ref().map_or(n.clone(), |b| format!("{n}/{b}")), json!(p.iter().map(|p| p.to_array()).collect::<Vec<_>>())) }).collect();
	Ok(json!({ "frames": list, "points": out }))
}
fn motion_matrices(doc: &Document, o: Id<Object>, list: &[f64]) -> Vec<glam::Mat4> {
	let plan = Plan::new(doc);
	list.par_iter().map(|t| World::new(&at_frame(&plan, doc, *t)).matrix(o)).collect()
}
fn retime(s: &mut Session, a: Retime) -> Result<Json> {
	let sc = s.doc.active_scene();
	let pivot = a.pivot.unwrap_or(sc.frame_start as f64);
	let k = match (a.from_fps, a.to_fps) {
		(None, None) => 1.0 / a.speed,
		(f, Some(t)) => t / f.unwrap_or(sc.fps) / a.speed,
		(Some(f), None) => sc.fps / f / a.speed,
	};
	if !k.is_finite() || k <= 0.0 {
		bail!("speed and rates have to be above 0");
	}
	if a.map.windows(2).any(|w| w[1][0] <= w[0][0] || w[1][1] < w[0][1]) {
		bail!("map: the pairs have to rise in both numbers");
	}
	let map = a.map.clone();
	let f = move |t: f64| {
		if map.len() < 2 {
			return pivot + (t - pivot) * k + map.first().map_or(0.0, |m| m[1] - m[0]);
		}
		if t <= map[0][0] {
			return t - map[0][0] + map[0][1];
		}
		let i = map.partition_point(|m| m[0] < t).min(map.len() - 1);
		let (a, b) = (map[i - 1], map[i]);
		if t > b[0] { t - b[0] + b[1] } else { a[1] + (b[1] - a[1]) * (t - a[0]) / (b[0] - a[0]) }
	};
	let all = a.pick.paths.is_empty() && a.pick.actions.is_empty() && a.pick.selected != Some(true);
	let p = if all { Pick { actions: s.doc.actions.iter().map(|x| x.1.name.clone()).collect(), selected: Some(false), ..a.pick.clone() } } else { a.pick.clone() };
	let l = keys::keys(s, &p).or_else(|e| if a.scene && all { Ok(Vec::new()) } else { Err(e) })?;
	let r = keys::change(s, &l, |x, c| {
		edit::retime(c, &x.keys, &|t| x.frame(f(x.time(t))));
		x.keys.len()
	});
	if a.scene && all {
		let sc = s.doc.active_scene_mut();
		sc.markers.iter_mut().for_each(|m| m.frame = f(m.frame));
		(sc.frame_start, sc.frame_end) = (f(sc.frame_start as f64).round() as _, f(sc.frame_end as f64).round() as _);
		if let Some(t) = a.to_fps {
			sc.fps = t;
		}
	}
	done(s, &l, r)
}
fn list(s: &mut Session, a: ListArg) -> Result<Json> {
	let d = &s.doc;
	let ok = |p: &str| a.filter.is_empty() || p.contains(&a.filter) || commands::wild(&a.filter, p);
	let mut out = Vec::new();
	for r in d.animated() {
		let an = d.anim(r).unwrap();
		if let Some(x) = d.actions.get(an.action) {
			for c in &x.curves {
				let p = keys::full(d, r, &c.path);
				if !ok(&p) {
					continue;
				}
				let mut j = json!({ "path": p, "action": x.name, "keys": c.samples.as_ref().map_or(c.keys.len(), |s| s.grid.len()) });
				if let Some((x, y)) = curve::range(c) {
					j["from"] = json!(x);
					j["to"] = json!(y);
				}
				if c.mute {
					j["mute"] = json!(true);
				}
				if !c.modifiers.is_empty() {
					j["modifiers"] = json!(c.modifiers.iter().map(|m| &m.kind).collect::<Vec<_>>());
				}
				out.push(j);
			}
		}
		if a.drivers {
			for x in &an.drivers {
				let p = keys::full(d, r, &x.path);
				if ok(&p) {
					out.push(json!({ "path": p, "driver": x.expression, "error": r3d_anim::plan::check_driver(d, r, x).err() }));
				}
			}
		}
		if !an.nla.is_empty() {
			out.push(json!({ "path": d.path_of(r), "nla_tracks": an.nla.iter().map(|t| json!({ "name": t.name, "strips": t.strips.len() })).collect::<Vec<_>>() }));
		}
	}
	Ok(json!(out))
}

pub fn register(r: &mut Registry) {
	r.add::<InsertKey, _, _>("anim.insert_key", "Insert Keyframe", "Record the present value of properties at the present frame. By paths, or by a keying set for the selected objects or bones.", insert).keys(&["object:I", "pose:I", "timeline:I", "dope:I", "graph:I"]).menu("Animation");
	r.add::<Keyed, _, _>("anim.delete_key", "Delete Keyframe", "Take the keys at one frame out of properties or of everything animated on the selection.", |s, a| {
		let frame = a.frame.unwrap_or(s.doc.active_scene().frame);
		let l = paths_or_set(s, &a.paths, &a.set, &a.objects, &a.bones)?;
		let mut n = 0;
		let mut of = Vec::new();
		for (slot, _) in l {
			let Some(x) = s.doc.anim(slot.of).cloned() else { continue };
			let f = nla::action_frame(&x, frame);
			let Some(act) = s.doc.actions.get_mut(x.action) else { continue };
			if let Some(i) = act.curves.iter().position(|c| c.path == slot.path && !c.locked) {
				if let Some(k) = edit::find(&act.curves[i], f) {
					edit::remove(&mut act.curves[i], &[k]);
					n += 1;
				}
				if act.curves[i].keys.is_empty() && act.curves[i].samples.is_none() {
					act.curves.remove(i);
				}
			}
			of.push(slot.of);
		}
		if n == 0 {
			bail!("there is no key at frame {frame}");
		}
		keys::refresh(&mut s.doc, of);
		Ok(json!({ "keys": n }))
	})
	.keys(&["object:Alt+I", "pose:Alt+I"])
	.menu("Animation");
	r.add::<Keyed, _, _>("anim.clear", "Clear Keyframes", "Remove whole curves: the animation of the selection, or of some properties. The present values stay.", |s, a| {
		let l = paths_or_set(s, &a.paths, &a.set, &a.objects, &a.bones)?;
		let mut n = 0;
		for (slot, _) in l {
			let Some(id) = s.doc.anim(slot.of).map(|x| x.action) else { continue };
			if let Some(act) = s.doc.actions.get_mut(id) {
				let k = act.curves.len();
				act.curves.retain(|c| c.path != slot.path || c.locked);
				n += k - act.curves.len();
			}
			if s.doc.actions.get(id).is_some_and(|a| a.curves.is_empty()) {
				s.doc.anim_mut(slot.of).unwrap().action = Id::NONE;
			}
		}
		Ok(json!({ "curves": n }))
	})
	.menu("Animation");
	r.add::<AutoKey, _, _>("anim.auto_key", "Auto Key", "With auto keying on (scene/tools/auto_keyframe), key what a transform has just changed; otherwise do nothing. Tools call this after a drag.", |s, a| {
		let who = keys::who(s, &a.objects, &a.bones)?;
		Ok(json!({ "keys": keys::auto_key(&mut s.doc, &a.set, &who)? }))
	});
	r.add::<KeyingSet, _, _>("anim.keying_set", "Keying Set", "Define a keying set of your own, remove one, or choose the active one. Without a name: list them all.", |s, a| {
		if !a.name.is_empty() {
			let built_in = keys::SETS.iter().any(|k| k.0 == a.name);
			let x = &mut s.doc.active_scene_mut().tools.extra;
			if !built_in {
				let Value::Map(m) = x.entry("keying_sets".into()).or_insert_with(|| Value::Map(Default::default())) else { bail!("the keying sets of this scene are damaged") };
				if a.paths.is_empty() {
					if m.remove(&a.name).is_none() {
						bail!("no keying set '{}'", a.name);
					}
				} else {
					m.insert(a.name.clone(), Value::List(a.paths.iter().map(|p| p.as_str().into()).collect()));
				}
			}
			let gone = !built_in && a.paths.is_empty();
			if a.active {
				x.insert("keying_set".into(), if gone { "" } else { a.name.as_str() }.into());
			}
		}
		let own: Vec<&String> = keys::custom_sets(&s.doc).map(|m| m.keys().collect()).unwrap_or_default();
		Ok(json!({ "active": extra_text(s, "keying_set"), "built_in": keys::SETS.iter().map(|k| json!({ "name": k.0, "label": k.1 })).collect::<Vec<_>>(), "own": own }))
	});
	r.add::<ListArg, _, _>("anim.list", "List Animation", "Every animated property with its keys, frames, modifiers and drivers.", list).no_undo();
	r.add::<Evaluate, _, _>("anim.evaluate", "Evaluate", "Values of properties over a range of frames, with curves, drivers and NLA.", |s, a| {
		let from = a.from.unwrap_or(s.doc.active_scene().frame);
		let list = frames(from, a.to.unwrap_or(from), a.step)?;
		let mut paths = Vec::new();
		for p in &a.paths {
			if p.contains('*') { paths.extend(keys::slots(&s.doc, p)?.iter().map(|x| keys::full(&s.doc, x.of, &x.path))) } else { paths.push(p.clone()) }
		}
		if paths.is_empty() {
			bail!("give the paths of the properties");
		}
		let v = curve_values(&s.doc, &paths, &list)?;
		Ok(json!({ "frames": list, "values": paths.into_iter().zip(v).collect::<serde_json::Map<_, _>>() }))
	})
	.no_undo();
	r.add::<Only, _, _>("anim.keys", "Read Keys", "The keys of curves: frame, value, interpolation, handles.", |s, a| {
		let l = keys::keys(s, &Pick { selected: a.pick.selected.or(Some(false)), ..a.pick })?;
		let out: Vec<Json> = l
			.iter()
			.map(|f| {
				let c = &s.doc.actions.get(f.action).unwrap().curves[f.curve];
				let k: Vec<Json> = f
					.keys
					.iter()
					.map(|i| {
						let k = &c.keys[*i];
						let mut j = json!({ "frame": f.time(k.frame), "value": k.value, "interp": k.interp.as_str() });
						if k.interp == Interp::Bezier {
							j["left"] = json!([k.left_x, k.left_y]);
							j["right"] = json!([k.right_x, k.right_y]);
							j["handles"] = json!([k.left_type.as_str(), k.right_type.as_str()]);
						}
						if k.selected {
							j["selected"] = json!(true);
						}
						if k.kind != KeyKind::Keyframe {
							j["kind"] = json!(k.kind.as_str());
						}
						j
					})
					.collect();
				json!({ "path": keys::full(&s.doc, f.of, &c.path), "keys": k })
			})
			.collect();
		Ok(json!(out))
	})
	.no_undo();

	r.add::<SelectKeys, _, _>("anim.select_keys", "Select Keys", "Select keys by curve, frame range and value range.", |s, a| {
		let all = Pick { selected: Some(false), ..a.pick.clone() };
		let l: Vec<Found> = match a.mode.as_str() {
			"set" | "add" | "remove" | "toggle" if !a.points.is_empty() => {
				let mut l = Vec::new();
				for (p, t) in &a.points {
					for mut f in keys::curves(s, &Pick { paths: vec![p.clone()], ..Default::default() })? {
						let c = &s.doc.actions.get(f.action).unwrap().curves[f.curve];
						if !c.locked {
							f.keys = t.iter().filter_map(|t| edit::find(c, f.frame(*t))).collect();
							l.push(f);
						}
					}
				}
				l
			}
			"none" | "invert" if a.pick.paths.is_empty() && a.pick.actions.is_empty() => keys::curves(s, &Pick::default())?,
			"set" | "add" | "remove" | "toggle" | "all" | "none" | "invert" => if a.more != 0 { keys::curves(s, &all)? } else { keys::keys(s, &all)? },
			m => bail!("mode: '{m}' is not one of set, add, remove, toggle, invert, all, none"),
		};
		if a.mode == "set" && a.more == 0 {
			// what has nothing selected stays shared with the undo steps
			let doc = &s.doc;
			let on = |f: &&Found| {
				let c = &doc.actions.get(f.action).unwrap().curves[f.curve];
				c.selected || c.keys.iter().any(|k| k.selected || k.selected_left || k.selected_right)
			};
			let everything: Vec<Found> = doc.actions.iter().flat_map(|(id, a)| (0..a.curves.len()).map(move |curve| Found { of: doc.scene.into(), action: id, curve, keys: Vec::new(), slope: 1.0, shift: 0.0 })).collect();
			let old: Vec<Found> = everything.into_par_iter().filter(|f| on(&f)).collect();
			keys::change(s, &old, |_, c| {
				c.selected = false;
				c.keys.iter_mut().for_each(|k| (k.selected, k.selected_left, k.selected_right) = (false, false, false));
				0
			});
		}
		let (lo, hi) = (a.low.unwrap_or(f64::MIN), a.high.unwrap_or(f64::MAX));
		let r = keys::change(s, &l, |f, c| {
			if a.more != 0 {
				for _ in 0..a.more.unsigned_abs().min(c.keys.len() as u32) {
					let old: Vec<bool> = c.keys.iter().map(|k| k.selected).collect();
					for i in 0..old.len() {
						let near = [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|j| old.get(j));
						c.keys[i].selected = if a.more > 0 { old[i] || near.into_iter().any(|x| *x) } else { old[i] && near.into_iter().all(|x| *x) };
					}
				}
			} else if matches!(a.mode.as_str(), "none" | "invert") {
				c.keys.iter_mut().for_each(|k| k.selected = a.mode == "invert" && !k.selected);
			} else {
				for i in &f.keys {
					let k = &mut c.keys[*i];
					if k.value < lo || k.value > hi {
						continue;
					}
					let to = |on: bool| match a.mode.as_str() {
						"remove" => false,
						"toggle" => !on,
						_ => true,
					};
					if a.handles.is_empty() {
						k.selected = to(k.selected);
						continue;
					}
					if a.handles != "right" {
						k.selected_left = to(k.selected_left);
					}
					if a.handles != "left" {
						k.selected_right = to(k.selected_right);
					}
				}
			}
			if a.handles.is_empty() || a.more != 0 || matches!(a.mode.as_str(), "none" | "invert") {
				c.keys.iter_mut().for_each(|k| (k.selected_left, k.selected_right) = (k.selected, k.selected));
			}
			let k = c.keys.iter().filter(|k| k.selected || k.selected_left || k.selected_right).count();
			if a.curves {
				c.selected = k > 0;
			}
			k
		});
		Ok(json!({ "selected": r["keys"] }))
	})
	.keys(&["dope:A", "graph:A"])
	.menu("Key/Select");
	r.add::<SetInterp, _, _>("anim.set_interpolation", "Interpolation Mode", "How the curve goes from the keys to the next ones.", |s, a| {
		on_keys(s, &a.pick, |f, c| {
			for i in &f.keys {
				c.keys[*i].interp = a.interp;
				if let Some(e) = a.easing {
					c.keys[*i].easing = e;
				}
			}
			curve::update_handles(c);
			f.keys.len()
		})
	})
	.keys(&["dope:T", "graph:T"])
	.menu("Key");
	r.add::<SetEasing, _, _>("anim.set_easing", "Easing Mode", "At which end sine, quad, bounce, elastic and the like do their work.", |s, a| {
		on_keys(s, &a.pick, |f, c| {
			f.keys.iter().for_each(|i| c.keys[*i].easing = a.easing);
			f.keys.len()
		})
	})
	.keys(&["dope:Ctrl+E", "graph:Ctrl+E"])
	.menu("Key");
	r.add::<SetHandles, _, _>("anim.set_handles", "Handle Type", "Type of the handles of Bezier keys.", |s, a| {
		let l = keys::find_keys(s, &a.pick, true)?;
		let r = keys::change(s, &l, |f, c| {
			for i in &f.keys {
				let k = &mut c.keys[*i];
				// one handle of a key may be selected alone
				let both = k.selected_left == k.selected_right;
				if both || k.selected_left {
					k.left_type = a.handles;
				}
				if both || k.selected_right {
					k.right_type = a.handles;
				}
			}
			curve::update_handles(c);
			f.keys.len()
		});
		done(s, &l, r)
	})
	.keys(&["dope:V", "graph:V"])
	.menu("Key");
	r.add::<SetExtrapolation, _, _>("anim.set_extrapolation", "Extrapolation Mode", "What curves do before their first and after their last key. Works on whole curves.", |s, a| {
		let l = keys::curves(s, &a.pick)?;
		if l.is_empty() {
			bail!("there are no curves");
		}
		let e = match a.extrapolation.as_str() {
			"constant" => Extrapolation::Constant,
			"linear" => Extrapolation::Linear,
			"cyclic" | "cyclic_offset" | "clear_cyclic" => Extrapolation::Constant,
			m => bail!("extrapolation: '{m}' is not one of constant, linear, cyclic, cyclic_offset, clear_cyclic"),
		};
		let r = keys::change(s, &l, |_, c| {
			if a.extrapolation != "clear_cyclic" && !a.extrapolation.starts_with("cyclic") {
				c.extrapolation = e;
				return 0;
			}
			c.modifiers.retain(|m| m.kind != "cycles");
			if a.extrapolation != "clear_cyclic" {
				edit::make_cyclic(c, a.extrapolation == "cyclic_offset");
			}
			0
		});
		done(s, &l, r)
	})
	.keys(&["dope:Shift+E", "graph:Shift+E"])
	.menu("Channel");
	r.add::<SetKind, _, _>("anim.set_key_type", "Keyframe Type", "Mark keys as breakdowns, extremes and so on.", |s, a| {
		on_keys(s, &a.pick, |f, c| {
			f.keys.iter().for_each(|i| c.keys[*i].kind = a.kind);
			f.keys.len()
		})
	})
	.keys(&["dope:R"])
	.menu("Key");
	r.add::<SetKey, _, _>("anim.set_key", "Set Key", "Change one key exactly: its frame, value and handles.", |s, a| {
		let l = keys::keys(s, &Pick { paths: vec![a.path.clone()], from: Some(a.frame), to: Some(a.frame), selected: Some(false), ..Default::default() })?;
		if l.len() != 1 {
			bail!("'{}' has several curves: name one component, such as {}/0", a.path, a.path);
		}
		let r = keys::change(s, &l, |f, c| {
			edit::rework(c, &f.keys, |_, k| {
				if let Some(t) = a.to {
					k.frame = f.frame(t);
				}
				if let Some(v) = a.value {
					k.value = v;
				}
				if let Some([x, y]) = a.left {
					(k.left_x, k.left_y, k.left_type) = (x.min(0.0), y, HandleType::Free);
				}
				if let Some([x, y]) = a.right {
					(k.right_x, k.right_y, k.right_type) = (x.max(0.0), y, HandleType::Free);
				}
				k.back = a.back.unwrap_or(k.back);
				k.amplitude = a.amplitude.unwrap_or(k.amplitude);
				k.period = a.period.unwrap_or(k.period);
			});
			1
		});
		done(s, &l, r)
	});
	r.add::<MoveKeys, _, _>("anim.move_keys", "Move Keys", "Move keys in time and value. Of keys that are not selected themselves, the selected handles move.", |s, a| {
		let l = keys::find_keys(s, &a.pick, true)?;
		let only = keys::only_selected(&a.pick);
		let r = keys::change(s, &l, |f, c| {
			let value = if a.normalized { a.value * curve::span(c).1 } else { a.value };
			let (whole, handles): (Vec<usize>, Vec<usize>) = f.keys.iter().partition(|i| !only || c.keys[**i].selected);
			for i in &handles {
				let k = &mut c.keys[*i];
				let (l, r) = (k.selected_left, k.selected_right);
				for (on, left) in [(l, true), (r, false)] {
					if on {
						edit::move_handle(k, left, a.frames * f.slope, value);
					}
				}
			}
			if whole.is_empty() {
				curve::update_handles(c);
				return handles.len();
			}
			let f = &Found { keys: whole, ..f.clone() };
			let old = a.copy.then(|| f.keys.iter().map(|i| c.keys[*i].clone()).collect::<Vec<_>>());
			let n = remap(c, &f.keys, |_, k| {
				let t = f.time(k.frame) + a.frames;
				k.frame = f.frame(if a.snap { t.round() } else { t });
				k.value += value;
			});
			for k in old.into_iter().flatten() {
				// where a copy landed on it, the copy stays
				if edit::find(c, k.frame).is_none() {
					let i = c.keys.partition_point(|x| x.frame < k.frame);
					c.keys.insert(i, Keyframe { selected: false, selected_left: false, selected_right: false, ..k });
				}
			}
			curve::update_handles(c);
			n
		});
		done(s, &l, r)
	})
	.keys(&["dope:G", "graph:G"])
	.menu("Key/Transform")
	.drag(Drag::Length("frames"));
	r.add::<ScaleKeys, _, _>("anim.scale_keys", "Scale Keys", "Stretch keys in time about a frame, and in value.", |s, a| {
		let pivot = a.pivot.unwrap_or(s.doc.active_scene().frame);
		on_keys(s, &a.pick, |f, c| {
			if a.value != 1.0 {
				let (m, h) = if a.normalized { curve::span(c) } else { (0.0, 1.0) };
				edit::scale_value(c, &f.keys, m + a.pivot_value * h, a.value);
			}
			let mut now = f.keys.clone();
			if a.time != 1.0 {
				now = edit::scale_time(c, &f.keys, f.frame(pivot), a.time);
			}
			if a.snap {
				edit::rework(c, &now, |_, k| k.frame = f.frame(f.time(k.frame).round()));
			}
			f.keys.len()
		})
	})
	.keys(&["dope:S", "graph:S"])
	.menu("Key/Transform")
	.drag(Drag::Factor("time"));
	r.add::<MoveKeys, _, _>("anim.duplicate_keys", "Duplicate Keys", "Copy keys and move the copies.", |s, a| {
		s.run("anim.move_keys", json!({ "paths": a.pick.paths, "actions": a.pick.actions, "from": a.pick.from, "to": a.pick.to, "selected": a.pick.selected, "frames": a.frames, "value": a.value, "normalized": a.normalized, "snap": a.snap, "copy": true }))
	})
	.keys(&["dope:Shift+D", "graph:Shift+D"])
	.menu("Key")
	.drag(Drag::Length("frames"));
	r.add::<Only, _, _>("anim.delete_keys", "Delete Keys", "Remove keys.", |s, a| {
		let l = keys::keys(s, &a.pick)?;
		let r = keys::change(s, &l, |f, c| {
			edit::remove(c, &f.keys);
			f.keys.len()
		});
		tidy(&mut s.doc, &l);
		done_all(s, &l, r)
	})
	.keys(&["dope:X", "graph:X", "dope:Delete", "graph:Delete"])
	.menu("Key");
	r.add::<Only, _, _>("anim.copy_keys", "Copy Keys", "Copy keys to paste them at another time or onto other objects and bones.", |s, a| {
		let l = keys::keys(s, &a.pick)?;
		let mut c = Copied { from: f64::MAX, ..Default::default() };
		for f in &l {
			let x = &s.doc.actions.get(f.action).unwrap().curves[f.curve];
			let k: Vec<Keyframe> = f.keys.iter().map(|i| Keyframe { frame: f.time(x.keys[*i].frame), ..x.keys[*i].clone() }).collect();
			c.from = k.iter().map(|k| k.frame).fold(c.from, f64::min);
			c.list.push((Slot { of: f.of, path: x.path.clone() }, x.path.clone(), k));
		}
		let n: usize = c.list.iter().map(|x| x.2.len()).sum();
		s.set_ext(c);
		Ok(json!({ "curves": l.len(), "keys": n }))
	})
	.keys(&["dope:Ctrl+C", "graph:Ctrl+C"])
	.menu("Key")
	.no_undo();
	r.add::<PasteKeys, _, _>("anim.paste_keys", "Paste Keys", "Paste copied keys so that the first one lands on the present frame.", paste).keys(&["dope:Ctrl+V", "graph:Ctrl+V"]).menu("Key");
	r.add::<MirrorKeys, _, _>("anim.mirror_keys", "Mirror Keys", "Turn keys round in time or in value.", |s, a| {
		let marks: Vec<f64> = s.doc.active_scene().markers.iter().filter(|m| m.selected).map(|m| m.frame).collect();
		let frame = s.doc.active_scene().frame;
		let at = match a.by.as_str() {
			"frame" => a.at.unwrap_or(frame),
			"value" => a.at.unwrap_or(0.0),
			"marker" => *marks.first().ok_or_else(|| anyhow!("select a marker first"))?,
			b => bail!("by: '{b}' is not one of frame, value, marker"),
		};
		on_keys(s, &a.pick, |f, c| {
			if a.by == "value" {
				edit::scale_value(c, &f.keys, at, -1.0);
			} else {
				edit::scale_time(c, &f.keys, f.frame(at), -1.0);
			}
			f.keys.len()
		})
	})
	.keys(&["dope:Ctrl+M", "graph:Ctrl+M"])
	.menu("Key");
	r.add::<SnapKeys, _, _>("anim.snap_keys", "Snap Keys", "Move keys onto whole frames, seconds, markers, the present frame or one value.", |s, a| {
		let (now, fps, marks) = (s.doc.active_scene().frame, s.doc.active_scene().fps, marker_frames(s));
		if a.snap == "marker" && marks.is_empty() {
			bail!("the scene has no markers");
		}
		if !matches!(a.snap.as_str(), "frame" | "current" | "second" | "marker" | "value" | "flat") {
			bail!("snap: '{}' is not one of frame, current, second, marker, value, flat", a.snap);
		}
		on_keys(s, &a.pick, |f, c| {
			remap(c, &f.keys, |_, k| {
				let t = f.time(k.frame);
				let to = match a.snap.as_str() {
					"frame" => t.round(),
					"current" => now,
					"second" => (t / fps).round() * fps,
					"marker" => marks.iter().copied().min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())).unwrap(),
					"value" => {
						k.value = a.value;
						return;
					}
					_ => {
						(k.left_y, k.right_y) = (0.0, 0.0);
						(k.left_type, k.right_type) = (HandleType::Aligned, HandleType::Aligned);
						return;
					}
				};
				k.frame = f.frame(to);
			})
		})
	})
	.keys(&["dope:Shift+S", "graph:Shift+S"])
	.menu("Key");
	r.add::<SampleKeys, _, _>("anim.sample_keys", "Sample Keys", "Put a key on every frame between the picked ones; the shape stays.", |s, a| {
		let far = std::sync::atomic::AtomicBool::new(false);
		let r = on_keys(s, &a.pick, |f, c| {
			let step = a.step.max(1e-3) * f.slope.abs();
			let spans: Vec<(f64, f64)> = f.keys.windows(2).filter(|w| w[1] == w[0] + 1).map(|w| (c.keys[w[0]].frame, c.keys[w[1]].frame)).collect();
			let mut n = 0;
			for (a, b) in spans {
				let many = (b - a) / step;
				if many.is_nan() || many > 1e5 {
					far.store(true, std::sync::atomic::Ordering::Relaxed);
					continue;
				}
				let mut t = a + step;
				let mut l = Vec::new();
				while t < b - edit::SAME {
					l.push((t, curve::raw(c, t)));
					t += step;
				}
				for (t, v) in l {
					let i = edit::insert(c, t, v, None);
					c.keys[i].selected = true;
					n += 1;
				}
			}
			n
		})?;
		if far.into_inner() {
			bail!("the keys lie too far apart for a step of {}", a.step);
		}
		Ok(r)
	})
	.keys(&["dope:Shift+Alt+O"])
	.menu("Key");
	r.add::<Bake, _, _>("anim.bake", "Bake Action", "Record the motion of objects or bones as it is seen, constraints, parents, drivers and NLA included, as keys on every frame.", bake).menu("Animation");
	r.add::<BakeCurves, _, _>("anim.bake_curves", "Bake Curves", "Turn curves with their modifiers and extrapolation into keys on every frame, or into samples.", |s, a| {
		let sc = s.doc.active_scene();
		let (x, y) = (a.start.unwrap_or(sc.frame_start as f64), a.end.unwrap_or(sc.frame_end as f64));
		frames(x, y, a.step)?;
		let l = keys::curves(s, &a.pick)?;
		let r = keys::change(s, &l, |f, c| {
			let (p, q) = (f.frame(x), f.frame(y));
			let v = edit::bake(c, p.min(q), p.max(q), a.step * f.slope.abs());
			let n = v.grid.len();
			if a.keys {
				c.keys = edit::to_keys(&v, Interp::Linear).into();
				c.samples = None;
			} else {
				c.samples = Some(v);
				c.keys.clear();
			}
			if a.remove_modifiers {
				c.modifiers.clear();
			}
			n
		});
		done(s, &l, r)
	})
	.menu("Channel");
	r.add::<Only, _, _>("anim.samples_to_keys", "Samples to Keys", "Turn sampled curves (captures, imports, simulations) into keys that can be edited.", |s, a| {
		let l = keys::curves(s, &a.pick)?;
		let r = keys::change(s, &l, |_, c| {
			let Some(v) = c.samples.take() else { return 0 };
			c.keys = edit::to_keys(&v, Interp::Linear).into();
			c.keys.len()
		});
		done(s, &l, r)
	})
	.menu("Channel");
	r.add::<Decimate, _, _>("anim.decimate", "Decimate Keys", "Fewer keys for nearly the same curve: Bezier curves are fitted so that the change stays below an error.", |s, a| {
		let worst = parking_lot::Mutex::new(0f64);
		let r = on_keys(s, &a.pick, |f, c| {
			let n = c.keys.len();
			let e = match a.ratio {
				Some(r) => edit::decimate_ratio(c, &f.keys, r.clamp(0.0, 1.0)),
				None => edit::decimate(c, &f.keys, a.error),
			};
			let mut w = worst.lock();
			*w = w.max(e);
			n - c.keys.len().min(n)
		})?;
		Ok(json!({ "curves": r["curves"], "removed": r["keys"], "error": worst.into_inner() }))
	})
	.menu("Key")
	.drag(Drag::Factor("ratio"));
	r.add::<Smooth, _, _>("anim.smooth", "Smooth Keys", "Take jitter out of keys, with a Gaussian or a Butterworth low-pass that does not shift the motion.", |s, a| {
		let fps = s.doc.active_scene().fps;
		if !matches!(a.method.as_str(), "gaussian" | "butterworth") {
			bail!("method: '{}' is not one of gaussian, butterworth", a.method);
		}
		on_keys(s, &a.pick, |f, c| {
			match a.method.as_str() {
				"butterworth" => edit::butterworth(c, &f.keys, a.cutoff, a.order, fps, a.factor),
				_ => edit::gaussian(c, &f.keys, a.sigma, a.factor),
			}
			f.keys.len()
		})
	})
	.keys(&["graph:Alt+O"])
	.menu("Key")
	.drag(Drag::Factor("factor"));
	r.add::<Clean, _, _>("anim.clean", "Clean Keys", "Remove keys that do nothing.", |s, a| {
		let l = keys::keys(s, &a.pick)?;
		let r = keys::change(s, &l, |f, c| edit::clean(c, &f.keys, a.threshold));
		if a.curves {
			for f in &l {
				if let Some(c) = s.doc.actions.get_mut(f.action).and_then(|x| x.curves.get_mut(f.curve))
					&& let Some(d) = nla::default_value(f.of, &split(&c.path))
					&& c.modifiers.is_empty()
					&& c.keys.iter().all(|k| (k.value - d).abs() < a.threshold)
				{
					c.keys.clear();
				}
			}
			tidy(&mut s.doc, &l);
		}
		done_all(s, &l, r)
	})
	.keys(&["dope:Ctrl+X"])
	.menu("Key");
	r.add::<Only, _, _>("anim.euler_filter", "Discontinuity (Euler) Filter", "Remove jumps of a whole turn, and flips to the other set of angles, from Euler rotation curves.", |s, a| {
		let l = keys::curves(s, &a.pick)?;
		let mut n = 0;
		let mut seen: Vec<(Id<Action>, String)> = Vec::new();
		for f in &l {
			let act = s.doc.actions.get(f.action).unwrap();
			let Some(head) = act.curves[f.curve].path.strip_suffix(|c: char| c.is_ascii_digit()).filter(|h| h.ends_with("rotation_euler/")).map(String::from) else { continue };
			if seen.contains(&(f.action, head.clone())) {
				continue;
			}
			seen.push((f.action, head.clone()));
			let at: Vec<usize> = (0..3).filter_map(|i| act.curves.iter().position(|c| c.path == format!("{head}{i}"))).collect();
			if at.len() < 3 {
				continue;
			}
			let mode = keys::full(&s.doc, f.of, head.trim_end_matches("rotation_euler/"));
			let mode = s.doc.get_value(&format!("{mode}rotation_mode")).ok().and_then(|v| RotationMode::from_name(v.as_str()?)).unwrap_or_default();
			let mid = keys::middle(mode);
			let act = s.doc.actions.get_mut(f.action).unwrap();
			let mut c: Vec<FCurve> = at.iter().map(|i| std::mem::take(&mut act.curves[*i])).collect();
			let [x, y, z] = &mut c[..] else { unreachable!() };
			n += edit::euler_filter([x, y, z], mid);
			at.iter().zip(c).for_each(|(i, c)| act.curves[*i] = c);
		}
		if seen.is_empty() {
			bail!("there are no Euler rotation curves");
		}
		done(s, &l, json!({ "rotations": seen.len(), "changed": n }))
	})
	.menu("Channel");
	r.add::<SlideArg, _, _>("anim.slide", "Slide Keys", "One slider for the picked keys: between their neighbours, towards the default, onto an ease, flatter or stronger.", |s, a| {
		on_keys(s, &a.pick, |f, c| {
			let d = nla::default_value(f.of, &split(&c.path)).unwrap_or(0.0);
			edit::slide(c, &f.keys, a.op, a.factor, d);
			f.keys.len()
		})
	})
	.keys(&["graph:D"])
	.menu("Key/Slider")
	.drag(Drag::Factor("factor"));
	r.add::<Jump, _, _>("anim.jump_key", "Jump to Keyframe", "Move the playhead to the next or previous key of the selection.", |s, a| {
		let l = keys::curves(s, &Pick { paths: a.paths.clone(), ..Default::default() })?;
		let now = s.doc.active_scene().frame;
		let mut t: Vec<f64> = l.iter().flat_map(|f| s.doc.actions.get(f.action).unwrap().curves[f.curve].keys.iter().map(|k| f.time(k.frame)).collect::<Vec<_>>()).collect();
		t.sort_by(f64::total_cmp);
		let e = edit::SAME;
		let to = match a.to.as_str() {
			"next" => t.iter().find(|t| **t > now + e),
			"previous" => t.iter().rev().find(|t| **t < now - e),
			"first" => t.first(),
			"last" => t.last(),
			m => bail!("to: '{m}' is not one of next, previous, first, last"),
		};
		let to = *to.ok_or_else(|| anyhow!("there is no key {}", if a.to == "next" { "after this frame" } else { "before this frame" }))?;
		s.go_to_frame(to);
		Ok(json!({ "frame": to }))
	})
	.keys(&["Up"])
	.menu("Animation")
	.no_undo();
	r.add::<AddModifier, _, _>("anim.add_modifier", "Add F-Curve Modifier", "Add cycles, noise, a function, limits and so on to curves.", |s, a| {
		let d = defs::def(DefKind::FModifier, &a.kind).ok_or_else(|| anyhow!("no curve modifier '{}'; there are {}", a.kind, defs::list(DefKind::FModifier).iter().map(|d| d.id.clone()).collect::<Vec<_>>().join(", ")))?;
		let given = a.params.clone().into_iter().collect();
		let params = commands::fill_params(&s.doc, &d, &given)?;
		let l = keys::curves(s, &a.pick)?;
		if l.is_empty() {
			bail!("there are no curves");
		}
		let r = keys::change(s, &l, |_, c| {
			let name = crate::names::unique(&d.label, |n| c.modifiers.iter().any(|m| m.name == n));
			c.modifiers.push(FModifier { name, kind: a.kind.clone(), influence: a.influence, params: params.clone(), ..Default::default() });
			0
		});
		done(s, &l, json!({ "curves": r["curves"] }))
	})
	.menu("Channel");
	r.add::<RemoveModifier, _, _>("anim.remove_modifier", "Remove F-Curve Modifier", "Remove modifiers from curves.", |s, a| {
		let l = keys::curves(s, &a.pick)?;
		let r = keys::change(s, &l, |_, c| {
			let k = c.modifiers.len();
			c.modifiers.retain(|m| !a.name.is_empty() && m.name != a.name && m.kind != a.name);
			k - c.modifiers.len()
		});
		done(s, &l, json!({ "removed": r["keys"] }))
	})
	.menu("Channel");
	r.add::<SetCurve, _, _>("anim.set_curve", "Set Curve", "Mute, lock, hide, select or group whole curves.", |s, a| {
		let l = keys::curves(s, &a.pick)?;
		let r = keys::change(s, &l, |_, c| {
			c.mute = a.mute.unwrap_or(c.mute);
			c.locked = a.locked.unwrap_or(c.locked);
			c.hidden = a.hidden.unwrap_or(c.hidden);
			c.selected = a.select.unwrap_or(c.selected);
			c.space = a.space.unwrap_or(c.space);
			if let Some(g) = &a.group {
				c.group = g.clone();
			}
			0
		});
		done(s, &l, json!({ "curves": r["curves"] }))
	})
	.menu("Channel");
	r.add::<Only, _, _>("anim.delete_curves", "Delete Curves", "Remove whole curves with all their keys.", |s, a| {
		let mut l = keys::curves(s, &a.pick)?;
		if a.pick.paths.is_empty() && a.pick.actions.is_empty() {
			l.retain(|f| s.doc.actions.get(f.action).unwrap().curves[f.curve].selected);
		}
		if l.is_empty() {
			bail!("no curve is selected");
		}
		// from the back, so that the numbers stay right
		l.sort_by_key(|f| std::cmp::Reverse(f.curve));
		for f in &l {
			s.doc.actions.get_mut(f.action).unwrap().curves.remove(f.curve);
		}
		Ok(json!({ "curves": l.len() }))
	})
	.menu("Channel");
	r.add::<MotionPath, _, _>("anim.motion_path", "Motion Path", "Where objects or bones are at every frame: one point per frame in world space.", motion_path).menu("Animation").no_undo();
	r.add::<Retime, _, _>("anim.retime", "Retime", "Play animation faster or slower, change the frame rate without changing the timing, or bend time by pairs of old and new frames. Without paths, actions or `selected`: everything.", retime).menu("Animation");
	r.add::<Rename, _, _>("anim.replace_path", "Replace in Paths", "Change the paths of curves, for example after a bone or a property got another name.", |s, a| {
		if a.from.is_empty() {
			bail!("from: give the text to look for");
		}
		let ids: Vec<Id<Action>> = if a.actions.is_empty() { s.doc.actions.ids() } else { a.actions.iter().map(|n| s.doc.actions.find(n).ok_or_else(|| anyhow!("no action '{n}'"))).collect::<Result<_>>()? };
		let mut n = 0;
		for id in ids {
			if !s.doc.actions.get(id).unwrap().curves.iter().any(|c| c.path.contains(&a.from)) {
				continue;
			}
			for c in &mut s.doc.actions.get_mut(id).unwrap().curves {
				if c.path.contains(&a.from) {
					c.path = c.path.replace(&a.from, &a.to);
					n += 1;
				}
			}
		}
		if n == 0 {
			bail!("no curve has '{}' in its path", a.from);
		}
		Ok(json!({ "curves": n }))
	});

	// ---- markers (scene.add_marker is in the core)
	r.add::<Marker, _, _>("marker.add", "Add Marker", "Mark a frame.", |s, a| {
		let f = a.frame.unwrap_or(s.doc.active_scene().frame);
		let sc = s.doc.active_scene_mut();
		sc.markers.iter_mut().for_each(|m| m.selected = false);
		let name = if a.name.is_empty() { format!("F_{f:.0}") } else { a.name.clone() };
		sc.markers.push(data::Marker { name: name.clone(), frame: f, camera: Id::NONE, selected: true });
		sc.markers.sort_by(|a, b| a.frame.total_cmp(&b.frame));
		Ok(json!({ "name": name, "frame": f }))
	})
	.keys(&["timeline:M", "dope:M"])
	.menu("Marker");
	r.add::<MarkerSet, _, _>("marker.set", "Change Markers", "Move, rename, copy or select markers, or bind a camera to them.", |s, a| {
		let cam = match a.camera.as_str() {
			"" => None,
			"-" => Some(Id::NONE),
			n => Some(s.object(n)?),
		};
		let now = s.doc.active_scene().frame;
		let sc = s.doc.active_scene_mut();
		let hit: Vec<usize> = (0..sc.markers.len()).filter(|i| if a.names.is_empty() { sc.markers[*i].selected } else { a.names.iter().any(|n| commands::wild(n, &sc.markers[*i].name)) }).collect();
		if hit.is_empty() {
			bail!("there is no such marker{}", if a.names.is_empty() { ": none is selected" } else { "" });
		}
		for i in &hit {
			let i = if a.copy {
				sc.markers.push(sc.markers[*i].clone());
				sc.markers[*i].selected = false;
				sc.markers.len() - 1
			} else {
				*i
			};
			let m = &mut sc.markers[i];
			m.frame += a.frames;
			if !a.rename.is_empty() {
				m.name = a.rename.clone();
			}
			m.camera = cam.unwrap_or(m.camera);
			m.selected = a.select.unwrap_or(m.selected);
		}
		sc.markers.sort_by(|a, b| a.frame.total_cmp(&b.frame));
		if cam.is_some() {
			s.go_to_frame(now);
		}
		Ok(json!({ "markers": hit.len() }))
	})
	.menu("Marker")
	.drag(Drag::Length("frames"));
	r.add::<MarkerSet, _, _>("marker.delete", "Delete Markers", "Remove markers by name, or the selected ones.", |s, a| {
		let m = &mut s.doc.active_scene_mut().markers;
		let n = m.len();
		m.retain(|m| if a.names.is_empty() { !m.selected } else { !a.names.iter().any(|x| commands::wild(x, &m.name)) });
		let n = n - m.len();
		if n == 0 {
			bail!("there is no such marker");
		}
		Ok(json!({ "markers": n }))
	})
	.keys(&["timeline:X"])
	.menu("Marker");
}
