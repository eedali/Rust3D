//! Tracks and strips.
use super::action::{strip_name, strip_of};
use super::{action_named, block};
use crate::keys;
use anyhow::{Result, anyhow, bail};
use r3d_anim::{edit, nla};
use r3d_core::*;
use serde_json::{Value as Json, json};

params! {
	Track {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Track by name
		track: String,
		/// New name
		name: String,
		/// Does nothing
		mute: Option<bool>,
		/// Only tracks with this mark play
		solo: Option<bool>,
		/// Cannot be changed
		locked: Option<bool>,
		/// Move up (positive) or down in the stack; higher tracks play over lower ones
		up: i32,
	}
	AddStrip {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Action to play
		action: String,
		/// Track. Default: the lowest one from the top with room; a new one when there is none
		track: String,
		/// Name of the strip
		name: String,
		/// First frame. Default: the present one
		start: Option<f64>,
		/// Length of a frame of the action on the timeline: 2 plays at half the speed
		scale: f64 = 1.0,
		/// How often it plays
		repeat: f64 = 1.0,
		/// replace | combine | add | subtract | multiply
		blend: NlaBlend,
		/// hold | hold_forward | nothing
		extend: NlaExtend = NlaExtend::HoldForward,
		/// Frames to fade in
		blend_in: f64,
		/// Frames to fade out
		blend_out: f64,
	}
	Strips {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strips by name; `*` stands for anything. Default: the selected ones
		strips: Vec<String>,
	}
	SetStrip {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strips by name; `*` stands for anything. Default: the selected ones
		strips: Vec<String>,
		/// New name
		name: String,
		/// First frame; the length stays
		start: Option<f64>,
		/// Last frame; the strip shows more or less of its repetitions
		end: Option<f64>,
		/// First frame of the action that is used
		action_start: Option<f64>,
		/// Last frame of the action that is used
		action_end: Option<f64>,
		/// Another action
		action: String,
		/// Length of a frame of the action on the timeline
		scale: Option<f64>,
		/// How often it plays
		repeat: Option<f64>,
		/// replace | combine | add | subtract | multiply
		blend: Option<NlaBlend>,
		/// hold | hold_forward | nothing
		extend: Option<NlaExtend>,
		/// Share of the strip in the result
		influence: Option<f32>,
		/// Record a key for the influence at this frame instead of setting it
		influence_frame: Option<f64>,
		/// Action frame shown at the present frame, recorded as a key: bends the time of the strip
		time: Option<f64>,
		/// Frames to fade in
		blend_in: Option<f64>,
		/// Frames to fade out
		blend_out: Option<f64>,
		/// Fade over the part that overlaps strips on other tracks
		auto_blend: bool,
		/// Play backwards
		reversed: Option<bool>,
		/// Does nothing
		mute: Option<bool>,
	}
	Select {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strips by name; `*` stands for anything
		strips: Vec<String> = vec!["*".into()],
		/// set | add | remove | none
		mode: String = "set".into(),
	}
	MoveStrips {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strips by name. Default: the selected ones
		strips: Vec<String>,
		/// Move by this many frames
		frames: f64,
		/// Move up by this many tracks
		tracks: i32,
		/// Land on whole frames
		snap: bool,
		/// Copy first and move the copies
		copy: bool,
	}
	ScaleStrips {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strips by name. Default: the selected ones
		strips: Vec<String>,
		/// Factor
		factor: f64 = 1.0,
		/// Frame that stays in place. Default: the start of the first strip
		pivot: Option<f64>,
	}
	SplitStrips {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strips by name. Default: the selected ones
		strips: Vec<String>,
		/// Frame of the cut. Default: the present one, or the middle of strips it does not touch
		frame: Option<f64>,
	}
	Transition {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Two strips that follow each other on a track. Default: the selected ones
		strips: Vec<String>,
	}
	Tweak {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// Strip whose action is edited. Empty = the selected one, or leave tweak mode when it is on
		strip: String,
		/// Leave tweak mode
		exit: bool,
		/// When leaving, make the strip as long as its action has become
		sync_length: bool = true,
	}
	BakeNla {
		/// Datablock: `objects/Rig`. Default: the active object
		path: String,
		/// First frame. Default: of the scene
		from: Option<f64>,
		/// Last frame. Default: of the scene
		to: Option<f64>,
		/// Frames from key to key
		step: f64 = 1.0,
		/// Name of the action
		name: String,
		/// Remove the tracks; off = they are muted
		clear: bool,
		/// Remove keys that a straight line replaces
		clean: bool = true,
	}
}
/// Track and number of the strips a command means.
fn find(s: &Session, of: DataRef, names: &[String]) -> Result<Vec<(usize, usize)>> {
	let a = s.doc.anim(of).unwrap();
	let mut out = Vec::new();
	for (t, x) in a.nla.iter().enumerate() {
		for (i, k) in x.strips.iter().enumerate() {
			if if names.is_empty() { k.selected } else { names.iter().any(|n| *n == k.name || commands::wild(n, &k.name)) } {
				if x.locked {
					bail!("track '{}' is locked", x.name);
				}
				out.push((t, i));
			}
		}
	}
	if out.is_empty() {
		let all: Vec<&str> = a.nla.iter().flat_map(|t| t.strips.iter().map(|s| s.name.as_str())).collect();
		bail!("{}; there are {}", if names.is_empty() { "no strip is selected".into() } else { format!("no strip '{}'", names.join("', '")) }, if all.is_empty() { "none".into() } else { all.join(", ") });
	}
	Ok(out)
}
fn free(t: &NlaTrack, a: f64, b: f64) -> bool {
	!t.locked && t.strips.iter().all(|s| s.end <= a + 1e-6 || s.start >= b - 1e-6)
}
/// Put a strip onto a track, or the next one above with room, or a new one.
fn place(a: &mut AnimData, mut at: usize, s: NlaStrip) -> usize {
	while at < a.nla.len() && !free(&a.nla[at], s.start, s.end) {
		at += 1;
	}
	if at >= a.nla.len() {
		let name = crate::names::unique("Track", |n| a.nla.iter().any(|t| t.name == n));
		a.nla.push(NlaTrack { name, ..Default::default() });
		at = a.nla.len() - 1;
	}
	a.nla[at].strips.push(s);
	a.nla[at].strips.sort_by(|a, b| a.start.total_cmp(&b.start));
	at
}
fn shift(s: &mut NlaStrip, d: f64) {
	s.start += d;
	s.end += d;
	for c in &mut s.curves {
		c.keys.iter_mut().for_each(|k| k.frame += d);
	}
	s.strips.iter_mut().for_each(|x| shift(x, d));
}
fn stretch(s: &mut NlaStrip, pivot: f64, k: f64) {
	let f = |t: f64| pivot + (t - pivot) * k;
	(s.start, s.end) = (f(s.start), f(s.end));
	s.scale *= k;
	s.blend_in *= k;
	s.blend_out *= k;
	for c in &mut s.curves {
		let all: Vec<usize> = (0..c.keys.len()).collect();
		edit::scale_time(c, &all, pivot, k);
	}
	s.strips.iter_mut().for_each(|x| stretch(x, pivot, k));
}
fn out_of_tweak(s: &Session, of: DataRef) -> Result<()> {
	if s.doc.anim(of).unwrap().tweak.is_some() {
		bail!("leave tweak mode first (nla.tweak)");
	}
	Ok(())
}
fn done(s: &mut Session, of: DataRef, j: Json) -> Result<Json> {
	keys::refresh(&mut s.doc, [of]);
	Ok(j)
}
/// Take strips out, highest number first.
fn take(a: &mut AnimData, l: &[(usize, usize)]) -> Vec<(usize, NlaStrip)> {
	let mut l = l.to_vec();
	l.sort_by(|a, b| b.cmp(a));
	let mut out: Vec<(usize, NlaStrip)> = l.into_iter().map(|(t, i)| (t, a.nla[t].strips.remove(i))).collect();
	out.reverse();
	out
}

pub fn register(r: &mut Registry) {
	r.add::<Track, _, _>("nla.add_track", "Add Track", "Add an empty track on top.", |s, a| {
		let of = block(s, &a.path)?;
		let x = s.doc.anim_mut(of).unwrap();
		let want = [a.name.as_str(), a.track.as_str(), "Track"].into_iter().find(|n| !n.is_empty()).unwrap();
		let name = crate::names::unique(want, |n| x.nla.iter().any(|t| t.name == n));
		x.nla.push(NlaTrack { name: name.clone(), mute: a.mute.unwrap_or(false), solo: a.solo.unwrap_or(false), locked: a.locked.unwrap_or(false), ..Default::default() });
		Ok(json!({ "track": name }))
	})
	.menu("NLA/Track");
	r.add::<Track, _, _>("nla.set_track", "Change Track", "Rename, mute, solo, lock or move a track.", |s, a| {
		let of = block(s, &a.path)?;
		let x = s.doc.anim_mut(of).unwrap();
		let i = x.nla.iter().position(|t| t.name == a.track).ok_or_else(|| anyhow!("no track '{}'; there are {}", a.track, x.nla.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")))?;
		let name = if a.name.is_empty() { String::new() } else { crate::names::unique(&a.name, |n| x.nla.iter().enumerate().any(|(k, t)| k != i && t.name == n)) };
		let t = &mut x.nla[i];
		if !name.is_empty() {
			if let Some(w) = x.tweak.as_mut().filter(|w| w.track == t.name) {
				w.track = name.clone();
			}
			t.name = name;
		}
		t.mute = a.mute.unwrap_or(t.mute);
		t.solo = a.solo.unwrap_or(t.solo);
		t.locked = a.locked.unwrap_or(t.locked);
		let to = (i as i32 + a.up).clamp(0, x.nla.len() as i32 - 1) as usize;
		let t = x.nla.remove(i);
		x.nla.insert(to, t);
		done(s, of, json!({ "place": to }))
	})
	.menu("NLA/Track");
	r.add::<Track, _, _>("nla.delete_track", "Delete Track", "Remove a track with its strips. The actions stay in the project.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let x = s.doc.anim_mut(of).unwrap();
		let n = x.nla.len();
		x.nla.retain(|t| t.name != a.track);
		if n == x.nla.len() {
			bail!("no track '{}'", a.track);
		}
		done(s, of, Json::Null)
	})
	.menu("NLA/Track");
	r.add::<AddStrip, _, _>("nla.add_strip", "Add Action Strip", "Play an action as a strip on a track.", |s, a| {
		let of = block(s, &a.path)?;
		let act = action_named(s, &a.action)?;
		let mut k = strip_of(&s.doc, act, Some(a.start.unwrap_or(s.doc.active_scene().frame)));
		(k.scale, k.repeat, k.blend, k.extend, k.blend_in, k.blend_out, k.selected) = (a.scale.max(1e-4), a.repeat.max(0.1), a.blend, a.extend, a.blend_in, a.blend_out, true);
		k.end = k.start + nla::natural_length(&k);
		let x = s.doc.anim_mut(of).unwrap();
		k.name = strip_name(x, if a.name.is_empty() { &k.name } else { &a.name });
		x.nla.iter_mut().for_each(|t| t.strips.iter_mut().for_each(|s| s.selected = false));
		let at = if a.track.is_empty() {
			// the topmost track, if there is room
			x.nla.len().saturating_sub(1)
		} else if let Some(i) = x.nla.iter().position(|t| t.name == a.track) {
			if !free(&x.nla[i], k.start, k.end) {
				bail!("track '{}' has no room from frame {} to {}", a.track, k.start, k.end);
			}
			i
		} else {
			x.nla.push(NlaTrack { name: a.track.clone(), ..Default::default() });
			x.nla.len() - 1
		};
		let (name, start, end) = (k.name.clone(), k.start, k.end);
		let t = place(x, at, k);
		let track = x.nla[t].name.clone();
		done(s, of, json!({ "strip": name, "track": track, "start": start, "end": end }))
	})
	.keys(&["nla:Shift+A"])
	.menu("NLA/Strip");
	r.add::<Transition, _, _>("nla.add_transition", "Add Transition", "Blend from the pose at the end of one strip to the start of the next one over the gap between them.", |s, a| {
		let of = block(s, &a.path)?;
		let l = find(s, of, &a.strips)?;
		let x = s.doc.anim_mut(of).unwrap();
		let mut names = Vec::new();
		for w in l.windows(2) {
			let ((t, i), (u, j)) = (w[0], w[1]);
			if t != u || j != i + 1 {
				continue;
			}
			let (p, q) = (x.nla[t].strips[i].end, x.nla[t].strips[j].start);
			if q - p > 1e-6 {
				let name = strip_name(x, "Transition");
				names.push((t, NlaStrip { name, kind: NlaKind::Transition, start: p, end: q, ..Default::default() }));
			}
		}
		if names.is_empty() {
			bail!("pick two strips that follow each other on one track with a gap between them");
		}
		let out: Vec<String> = names.iter().map(|n| n.1.name.clone()).collect();
		for (t, k) in names {
			place(x, t, k);
		}
		done(s, of, json!({ "strips": out }))
	})
	.keys(&["nla:Shift+T"])
	.menu("NLA/Strip");
	r.add::<SetStrip, _, _>("nla.set_strip", "Change Strip", "Timing, blending, influence and fades of strips.", |s, a| {
		let of = block(s, &a.path)?;
		let l = find(s, of, &a.strips)?;
		let act = if a.action.is_empty() { None } else { Some(action_named(s, &a.action)?) };
		let now = s.doc.active_scene().frame;
		let x = s.doc.anim_mut(of).unwrap();
		for (t, i) in &l {
			let name = if a.name.is_empty() { None } else { Some(strip_name(x, &a.name)) };
			// how much of the fades other tracks cover
			let me = (x.nla[*t].strips[*i].start, x.nla[*t].strips[*i].end);
			let others: Vec<(f64, f64)> = x.nla.iter().enumerate().filter(|y| y.0 != *t).flat_map(|y| y.1.strips.iter().map(|k| (k.start, k.end))).collect();
			let k = &mut x.nla[*t].strips[*i];
			if let Some(n) = name {
				if let Some(w) = x.tweak.as_mut().filter(|w| w.strip == k.name) {
					w.strip = n.clone();
				}
				k.name = n;
			}
			if let Some(a) = act {
				k.action = a;
			}
			let old = nla::natural_length(k);
			let ran = (k.end - k.start) / old.max(1e-9);
			k.action_start = a.action_start.unwrap_or(k.action_start);
			k.action_end = a.action_end.unwrap_or(k.action_end).max(k.action_start + 1e-3);
			k.scale = a.scale.unwrap_or(k.scale).max(1e-4);
			k.repeat = a.repeat.unwrap_or(k.repeat).max(0.1);
			if k.kind == NlaKind::Clip && (nla::natural_length(k) - old).abs() > 1e-9 {
				k.end = k.start + nla::natural_length(k) * ran;
			}
			if let Some(v) = a.start {
				let d = v - k.start;
				shift(k, d);
			}
			if let Some(v) = a.end {
				k.end = v.max(k.start + 1e-3);
				if k.kind == NlaKind::Clip {
					k.repeat = (k.end - k.start) / ((k.action_end - k.action_start) * k.scale).max(1e-9);
				}
			}
			k.blend = a.blend.unwrap_or(k.blend);
			k.extend = a.extend.unwrap_or(k.extend);
			let mut key = |n: &str, f: f64, v: f64| {
				let c = match k.curves.iter_mut().position(|c| c.path == n) {
					Some(i) => &mut k.curves[i],
					None => {
						k.curves.push(FCurve { path: n.into(), ..Default::default() });
						k.curves.last_mut().unwrap()
					}
				};
				edit::insert(c, f, v, None);
			};
			if let (Some(v), Some(f)) = (a.influence, a.influence_frame) {
				key("influence", f, v as f64);
			}
			if let Some(v) = a.time {
				key("time", now, v);
			}
			if let (Some(v), None) = (a.influence, a.influence_frame) {
				k.influence = v.clamp(0.0, 1.0);
				k.curves.retain(|c| c.path != "influence");
			}
			if a.auto_blend {
				let (s0, e0) = me;
				k.blend_in = others.iter().filter(|o| o.0 <= s0 && o.1 > s0 && o.1 < e0).map(|o| o.1 - s0).fold(0.0, f64::max);
				k.blend_out = others.iter().filter(|o| o.1 >= e0 && o.0 < e0 && o.0 > s0).map(|o| e0 - o.0).fold(0.0, f64::max);
			}
			k.blend_in = a.blend_in.unwrap_or(k.blend_in).clamp(0.0, k.end - k.start);
			k.blend_out = a.blend_out.unwrap_or(k.blend_out).clamp(0.0, k.end - k.start);
			k.reversed = a.reversed.unwrap_or(k.reversed);
			k.mute = a.mute.unwrap_or(k.mute);
		}
		for t in &mut x.nla {
			t.strips.sort_by(|a, b| a.start.total_cmp(&b.start));
			if let Some(w) = t.strips.windows(2).find(|w| w[0].end > w[1].start + 1e-6) {
				bail!("strips '{}' and '{}' would overlap on track '{}'; move one of them to another track with nla.move_strips", w[0].name, w[1].name, t.name);
			}
		}
		done(s, of, json!({ "strips": l.len() }))
	})
	.menu("NLA/Strip");
	r.add::<Select, _, _>("nla.select", "Select Strips", "Select strips by name.", |s, a| {
		let of = block(s, &a.path)?;
		let x = s.doc.anim_mut(of).unwrap();
		let mut n = 0;
		for k in x.nla.iter_mut().flat_map(|t| &mut t.strips) {
			let hit = a.strips.iter().any(|w| *w == k.name || commands::wild(w, &k.name));
			k.selected = match a.mode.as_str() {
				"set" => hit,
				"add" => k.selected || hit,
				"remove" => k.selected && !hit,
				"none" => false,
				m => bail!("mode: '{m}' is not one of set, add, remove, none"),
			};
			n += k.selected as usize;
		}
		Ok(json!({ "selected": n }))
	})
	.keys(&["nla:A"])
	.menu("NLA/Select");
	r.add::<MoveStrips, _, _>("nla.move_strips", "Move Strips", "Move strips in time and to other tracks. Where there is no room they go to the next track above.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let l = find(s, of, &a.strips)?;
		let x = s.doc.anim_mut(of).unwrap();
		let mut moved: Vec<(usize, NlaStrip)> = if a.copy { l.iter().map(|(t, i)| (*t, x.nla[*t].strips[*i].clone())).collect() } else { take(x, &l) };
		if a.copy {
			l.iter().for_each(|(t, i)| x.nla[*t].strips[*i].selected = false);
		}
		let mut names = Vec::new();
		for (t, k) in &mut moved {
			let to = k.start + a.frames;
			let d = if a.snap { to.round() } else { to } - k.start;
			shift(k, d);
			if a.copy {
				k.name = strip_name(x, &k.name);
			}
			names.push(k.name.clone());
			let at = (*t as i32 + a.tracks).max(0) as usize;
			place(x, at, k.clone());
		}
		done(s, of, json!({ "strips": names }))
	})
	.keys(&["nla:G"])
	.menu("NLA/Strip")
	.drag(Drag::Length("frames"));
	r.add::<MoveStrips, _, _>("nla.duplicate_strips", "Duplicate Strips", "Copy strips and move the copies. Both play the same action.", |s, a| s.run("nla.move_strips", json!({ "path": a.path, "strips": a.strips, "frames": a.frames, "tracks": a.tracks, "snap": a.snap, "copy": true }))).keys(&["nla:Shift+D"]).menu("NLA/Strip").drag(Drag::Length("frames"));
	r.add::<ScaleStrips, _, _>("nla.scale_strips", "Scale Strips", "Stretch strips in time.", |s, a| {
		if a.factor <= 0.0 {
			bail!("the factor has to be above 0; play a strip backwards with nla.set_strip reversed");
		}
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let l = find(s, of, &a.strips)?;
		let x = s.doc.anim_mut(of).unwrap();
		let moved = take(x, &l);
		let pivot = a.pivot.unwrap_or_else(|| moved.iter().map(|m| m.1.start).fold(f64::MAX, f64::min));
		for (t, mut k) in moved {
			stretch(&mut k, pivot, a.factor);
			place(x, t, k);
		}
		done(s, of, json!({ "strips": l.len() }))
	})
	.keys(&["nla:S"])
	.menu("NLA/Strip")
	.drag(Drag::Factor("factor"));
	r.add::<SplitStrips, _, _>("nla.split_strips", "Split Strips", "Cut strips in two at a frame.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let l = find(s, of, &a.strips)?;
		let at = a.frame.unwrap_or(s.doc.active_scene().frame);
		let x = s.doc.anim_mut(of).unwrap();
		let mut names = Vec::new();
		for (t, k) in take(x, &l) {
			let inside = |f: f64| f > k.start + 1e-3 && f < k.end - 1e-3;
			let f = if inside(at) { at } else if a.frame.is_none() { 0.5 * (k.start + k.end) } else { bail!("frame {at} is not inside strip '{}'", k.name) };
			let (mut p, mut q) = (k.clone(), k.clone());
			(p.end, p.blend_out, q.start, q.blend_in) = (f, 0.0, f, 0.0);
			match k.kind {
				NlaKind::Transition => bail!("a transition cannot be cut"),
				NlaKind::Meta => {
					p.strips.retain(|s| s.start < f);
					q.strips.retain(|s| s.end > f);
				}
				NlaKind::Clip => {
					let len = (k.action_end - k.action_start) * k.scale;
					let done = (f - k.start) / len;
					if k.repeat <= 1.0 + 1e-9 {
						// each half shows its part of the action
						let cut = nla::to_action(&k, f);
						if k.reversed { (p.action_start, q.action_end) = (cut, cut) } else { (p.action_end, q.action_start) = (cut, cut) }
						(p.repeat, q.repeat) = (1.0, 1.0);
					} else if (done - done.round()).abs() < 1e-6 {
						(p.repeat, q.repeat) = (done.round(), k.repeat - done.round());
					} else {
						// in the middle of a repetition: the second half gets a time curve that goes on where the first stops
						p.repeat = done;
						q.repeat = k.repeat - done;
						let mut c = FCurve { path: "time".into(), ..Default::default() };
						let mut u = f;
						let mut next = k.start + done.ceil() * len;
						while u < k.end - 1e-6 {
							let e = next.min(k.end);
							edit::insert(&mut c, u, nla::to_action(&k, u + 1e-6), Some(Interp::Linear));
							// just before the jump back, or exactly at the end
							let g = if e < k.end - 1e-6 { e - 2e-3 } else { e };
							edit::insert(&mut c, g, nla::to_action(&k, g - 1e-6), Some(Interp::Constant));
							u = e;
							next += len;
						}
						q.curves.retain(|c| c.path != "time");
						q.curves.push(c);
					}
				}
			}
			q.name = strip_name(&AnimData { nla: x.nla.iter().cloned().chain([NlaTrack { strips: vec![p.clone()], ..Default::default() }]).collect(), ..Default::default() }, &k.name);
			names.push(q.name.clone());
			place(x, t, p);
			place(x, t, q);
		}
		done(s, of, json!({ "strips": names }))
	})
	.keys(&["nla:Y"])
	.menu("NLA/Strip");
	r.add::<Strips, _, _>("nla.swap_strips", "Swap Strips", "Two strips change places.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let l = find(s, of, &a.strips)?;
		let [p, q] = l[..] else { bail!("pick exactly two strips, not {}", l.len()) };
		let x = s.doc.anim_mut(of).unwrap();
		let mut m = take(x, &[p, q]);
		let ((t, mut b), (u, mut c)) = (m.remove(0), m.remove(0));
		if t == u {
			// they keep the outer ends of the pair
			let (d, e) = (c.end - b.end, b.start - c.start);
			shift(&mut b, d);
			shift(&mut c, e);
		} else {
			let d = c.start - b.start;
			shift(&mut b, d);
			shift(&mut c, -d);
		}
		place(x, u, b);
		place(x, t, c);
		done(s, of, Json::Null)
	})
	.keys(&["nla:Alt+F"])
	.menu("NLA/Strip");
	r.add::<Strips, _, _>("nla.delete_strips", "Delete Strips", "Remove strips. Their actions stay in the project.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let l = find(s, of, &a.strips)?;
		let n = take(s.doc.anim_mut(of).unwrap(), &l).len();
		done(s, of, json!({ "strips": n }))
	})
	.keys(&["nla:X", "nla:Delete"])
	.menu("NLA/Strip");
	r.add::<Strips, _, _>("nla.make_meta", "Make Meta Strip", "Put strips of a track into one that can be moved, faded and stretched as a whole.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let l = find(s, of, &a.strips)?;
		let x = s.doc.anim_mut(of).unwrap();
		let mut names = Vec::new();
		let mut tracks: Vec<usize> = l.iter().map(|x| x.0).collect();
		tracks.dedup();
		for t in tracks {
			let own: Vec<_> = l.iter().copied().filter(|x| x.0 == t).collect();
			// one meta per run of neighbours
			let mut runs: Vec<Vec<(usize, usize)>> = Vec::new();
			for k in own {
				match runs.last_mut().filter(|r| r.last().unwrap().1 + 1 == k.1) {
					Some(r) => r.push(k),
					None => runs.push(vec![k]),
				}
			}
			for r in runs.into_iter().rev() {
				let kids: Vec<NlaStrip> = take(x, &r).into_iter().map(|k| k.1).collect();
				let name = strip_name(x, "Meta");
				names.push(name.clone());
				place(x, t, NlaStrip { name, kind: NlaKind::Meta, start: kids[0].start, end: kids.last().unwrap().end, extend: kids.last().unwrap().extend, strips: kids, selected: true, ..Default::default() });
			}
		}
		done(s, of, json!({ "strips": names }))
	})
	.keys(&["nla:Ctrl+G"])
	.menu("NLA/Strip");
	r.add::<Strips, _, _>("nla.clear_meta", "Remove Meta Strips", "Take the strips out of a meta strip again.", |s, a| {
		let of = block(s, &a.path)?;
		let l = find(s, of, &a.strips)?;
		let x = s.doc.anim_mut(of).unwrap();
		let mut n = 0;
		for (t, m) in take(x, &l) {
			if m.kind != NlaKind::Meta {
				place(x, t, m);
				continue;
			}
			for k in m.strips {
				place(x, t, k);
				n += 1;
			}
		}
		if n == 0 {
			bail!("none of them is a meta strip");
		}
		done(s, of, json!({ "strips": n }))
	})
	.keys(&["nla:Ctrl+Alt+G"])
	.menu("NLA/Strip");
	r.add::<Tweak, _, _>("nla.tweak", "Tweak Mode", "Edit the action of a strip while the tracks below play: keys go into the strip's action at the right time and with the right values. Run it again to leave.", |s, a| {
		let of = block(s, &a.path)?;
		let on = s.doc.anim(of).unwrap().tweak.clone();
		if let Some(w) = on.filter(|_| a.exit || a.strip.is_empty()) {
			let range = s.doc.actions.get(s.doc.anim(of).unwrap().action).and_then(Action::range);
			let x = s.doc.anim_mut(of).unwrap();
			if let (Some((t, i)), Some((p, q)), true) = (nla::tweaked(x), range, a.sync_length) {
				let room = x.nla[t].strips.get(i + 1).map_or(f64::MAX, |n| n.start);
				let before = i.checked_sub(1).map_or(f64::MIN, |j| x.nla[t].strips[j].end);
				let k = &mut x.nla[t].strips[i];
				if (p < k.action_start - 1e-3 || q > k.action_end + 1e-3) && k.repeat <= 1.0 && !k.reversed {
					let start = nla::to_timeline(k, p).max(before);
					let end = nla::to_timeline(k, q).min(room);
					let (f, g) = (nla::from_timeline(k, start.min(k.start)), nla::from_timeline(k, end.max(k.end)));
					(k.start, k.end, k.action_start, k.action_end) = (start.min(k.start), end.max(k.end), f, g);
				}
			}
			x.action = w.stash;
			x.tweak = None;
			return done(s, of, json!({ "tweak": false }));
		}
		if a.exit {
			bail!("tweak mode is not on");
		}
		let names: Vec<String> = if a.strip.is_empty() { Vec::new() } else { vec![a.strip.clone()] };
		let (t, i) = find(s, of, &names)?[0];
		let x = s.doc.anim_mut(of).unwrap();
		let k = &x.nla[t].strips[i];
		if k.kind != NlaKind::Clip {
			bail!("'{}' has no action of its own", k.name);
		}
		// from one strip straight to another
		let stash = x.tweak.as_ref().map_or(x.action, |w| w.stash);
		let (act, name) = (k.action, k.name.clone());
		x.tweak = Some(NlaTweak { track: x.nla[t].name.clone(), strip: name.clone(), stash });
		x.action = act;
		done(s, of, json!({ "tweak": true, "strip": name }))
	})
	.keys(&["nla:Tab"])
	.menu("NLA");
	r.add::<BakeNla, _, _>("nla.bake", "Bake NLA", "Turn all tracks into one action with the same motion.", |s, a| {
		let of = block(s, &a.path)?;
		out_of_tweak(s, of)?;
		let sc = s.doc.active_scene();
		let (p, q) = (a.from.unwrap_or(sc.frame_start as f64), a.to.unwrap_or(sc.frame_end as f64));
		let n = ((q - p) / a.step.max(1e-3)).floor() as i64;
		if n < 1 {
			bail!("the range from {p} to {q} is empty");
		}
		let an = s.doc.anim(of).unwrap();
		if an.nla.is_empty() {
			bail!("there are no tracks");
		}
		let m = nla::Mix::new(&s.doc, of, an);
		let mut curves: Vec<FCurve> = m.paths.iter().map(|p| FCurve { path: p.clone(), ..Default::default() }).collect();
		for t in super::anim::frames(p, q, a.step)? {
			for (c, v) in curves.iter_mut().zip(m.eval(t)).filter(|x| x.1.is_finite()) {
				c.keys.push(Keyframe::with(t, v, Interp::Linear));
			}
		}
		curves.retain(|c| !c.keys.is_empty());
		for c in &mut curves {
			r3d_anim::curve::update_handles(c);
			if a.clean {
				let all: Vec<usize> = (0..c.keys.len()).collect();
				edit::clean(c, &all, 1e-6);
			}
		}
		let k = curves.len();
		let name = if a.name.is_empty() { format!("{}Baked", s.doc.name_of(of).unwrap_or("")) } else { a.name };
		let id = s.doc.actions.add(Action { name, curves, ..Default::default() });
		let name = s.doc.actions.get(id).unwrap().name.clone();
		let x = s.doc.anim_mut(of).unwrap();
		x.action = id;
		if a.clear { x.nla.clear() } else { x.nla.iter_mut().for_each(|t| (t.mute, t.solo) = (true, false)) }
		done(s, of, json!({ "action": name, "curves": k, "frames": n + 1 }))
	})
	.menu("NLA");
	r.add::<Strips, _, _>("nla.list", "List NLA", "Tracks and strips, from the bottom to the top.", |s, a| {
		fn strip(d: &Document, k: &NlaStrip) -> Json {
			let mut j = json!({ "name": k.name, "kind": k.kind.as_str(), "start": k.start, "end": k.end });
			if k.kind == NlaKind::Clip {
				j["action"] = json!(d.actions.get(k.action).map(|a| &a.name));
				j["frames"] = json!([k.action_start, k.action_end]);
				j["scale"] = json!(k.scale);
				j["repeat"] = json!(k.repeat);
			}
			if k.kind != NlaKind::Transition {
				j["blend"] = json!(k.blend.as_str());
				j["influence"] = json!(k.influence);
			}
			if !k.strips.is_empty() {
				j["strips"] = k.strips.iter().map(|x| strip(d, x)).collect();
			}
			for (n, on) in [("mute", k.mute), ("selected", k.selected), ("reversed", k.reversed)] {
				if on {
					j[n] = json!(true);
				}
			}
			j
		}
		let of = block(s, &a.path)?;
		let x = s.doc.anim(of).unwrap();
		Ok(json!({
			"tracks": x.nla.iter().map(|t| json!({ "name": t.name, "mute": t.mute, "solo": t.solo, "locked": t.locked, "strips": t.strips.iter().map(|k| strip(&s.doc, k)).collect::<Vec<_>>() })).collect::<Vec<_>>(),
			"tweak": x.tweak.as_ref().map(|t| &t.strip),
			"action": s.doc.actions.get(x.action).map(|a| &a.name),
		}))
	})
	.no_undo();
}
