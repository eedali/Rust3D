//! frame.*: drawings on the time line. A drawing shows from its frame until the next one starts.
use super::*;
use crate::{keys, tween};
use r3d_core::command::Drag;
use serde_json::json;

/// Which drawings.
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
struct Frames {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer names, * and ? stand for anything; empty = the active layer
	layers: Vec<String>,
	/// The drawing that starts at this frame; empty = see `which`
	frame: Option<i32>,
	/// current (the one showing), selected, all
	which: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Insert {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer names, * and ? stand for anything; empty = the active layer
	layers: Vec<String>,
	/// Default: the present frame
	frame: Option<i32>,
	/// Start with a copy of the drawing before instead of an empty one
	copy: bool,
	/// Push the later drawings back by this many frames
	shift: i32,
	/// Name, for cues that call it up
	name: String,
	/// keyframe, breakdown, extreme, jitter, moving_hold
	kind: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Move {
	#[serde(flatten)]
	which: Frames,
	/// Frames to move by
	by: i32,
	/// Frame the first one goes to
	to: Option<i32>,
	/// Leave the originals and move copies
	copy: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Scale {
	#[serde(flatten)]
	which: Frames,
	/// Factor for the distances: 2 = twice as slow
	time: f64,
	/// Frame that stays in place; default: the present one
	pivot: Option<f64>,
}
impl Default for Scale {
	fn default() -> Self {
		Scale { which: Frames::default(), time: 1.0, pivot: None }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Hold {
	#[serde(flatten)]
	which: Frames,
	/// How many frames the drawing shows; what comes after moves along
	frames: Option<i32>,
	/// Longer (or shorter) by this many frames
	by: i32,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Exposure {
	#[serde(flatten)]
	which: Frames,
	/// Frames each drawing is shown: 1 = on ones, 2 = on twos
	step: Option<i32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Tween {
	#[serde(flatten)]
	which: Frames,
	/// constant (hold), linear, sine, quad, cubic, expo, back, bounce, elastic, bezier
	tween: String,
	/// auto, ease_in, ease_out, ease_in_out
	easing: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Between {
	#[serde(flatten)]
	which: Frames,
	/// Place between the two drawings: 0 = like the first, 1 = like the second. Default: by the present frame.
	factor: Option<f32>,
	/// Make a whole run of in-betweens, one every so many frames
	step: i32,
	/// linear, smooth, ease_in, ease_out, ease_in_out, back_out ...
	ease: String,
	/// How strokes find each other: auto (name, then order), order, likeness
	match_by: String,
	/// Only for the selected strokes
	selected: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Rename {
	#[serde(flatten)]
	which: Frames,
	/// New name; empty takes the name away
	name: String,
	/// keyframe, breakdown, extreme, jitter, moving_hold
	kind: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Select {
	#[serde(flatten)]
	which: Frames,
	/// set, add, remove, all, none, invert
	action: String,
	/// Frames from .. to, both included
	range: Option<[i32; 2]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Jump {
	/// Drawing object; empty = the active one
	object: String,
	/// To the drawing before instead of the next one
	back: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Paste {
	/// Drawing object; empty = the active one
	object: String,
	/// Layer; empty = the active one, or the layers of the same names when drawings of several were copied
	layer: String,
	/// Default: the present frame
	frame: Option<i32>,
}
/// Drawings copied with frame.copy: layers by name, drawings by distance from the first of all.
#[derive(Default)]
struct Clip(Vec<(String, Vec<(i32, DrawingFrame)>)>);

type Tagged = Vec<(Option<usize>, DrawingFrame)>;

impl Frames {
	fn layers(&self, s: &Session) -> Result<(Id<Drawing>, Vec<usize>)> {
		let (_, id) = drawing_of(s, &self.object)?;
		let d = s.doc.drawings.get(id).unwrap();
		if self.layers.is_empty() {
			return Ok((id, vec![writable(d, "")?]));
		}
		let mut v = Vec::new();
		for n in &self.layers {
			let k = v.len();
			v.extend((0..d.layers.len()).filter(|i| !d.layers[*i].group && !d.layers[*i].locked && wild(n, &d.layers[*i].name)));
			if v.len() == k {
				writable(d, n)?;
			}
		}
		v.sort_unstable();
		v.dedup();
		Ok((id, v))
	}
	/// (layer, drawings) that are meant.
	fn find(&self, s: &Session) -> Result<(Id<Drawing>, Vec<(usize, Vec<usize>)>)> {
		let (id, layers) = self.layers(s)?;
		let d = s.doc.drawings.get(id).unwrap();
		let t = now(s);
		let mut out = Vec::new();
		for li in layers {
			let l = &d.layers[li];
			let v: Vec<usize> = match (self.frame, self.which.as_str()) {
				(Some(f), _) => frame_of(l, Some(f), t).into_iter().collect(),
				(_, "" | "current") => frame_of(l, None, t).into_iter().collect(),
				(_, "selected") => (0..l.frames.len()).filter(|i| l.frames[*i].selected).collect(),
				(_, "all") => (0..l.frames.len()).collect(),
				(_, w) => bail!("which: '{w}' is not one of current, selected, all"),
			};
			if !v.is_empty() {
				out.push((li, v));
			}
		}
		if out.is_empty() {
			bail!(match (self.frame, self.which.as_str()) {
				(Some(f), _) => format!("no drawing starts at frame {f}"),
				(_, "selected") => "select drawings on the time line first".into(),
				_ => "no drawing shows at this frame; insert one with frame.insert".into(),
			});
		}
		Ok((id, out))
	}
}
/// Change the drawings of a layer freely; order, doubles and animation are put right afterwards. Later entries win a frame.
pub fn rearrange<R>(s: &mut Session, id: Id<Drawing>, li: usize, f: impl FnOnce(&mut Tagged) -> R) -> R {
	let l = &mut s.doc.drawings.get_mut(id).unwrap().layers[li];
	let (name, n) = (l.name.clone(), l.frames.len());
	let mut v: Tagged = std::mem::take(&mut l.frames).into_iter().enumerate().map(|(i, f)| (Some(i), f)).collect();
	let r = f(&mut v);
	v.sort_by_key(|x| x.1.frame);
	let mut out: Tagged = Vec::with_capacity(v.len());
	for x in v {
		if out.last().is_some_and(|l| l.1.frame == x.1.frame) {
			out.pop();
		}
		out.push(x);
	}
	let mut to = vec![None; n];
	for (i, x) in out.iter().enumerate() {
		if let Some(o) = x.0 {
			to[o] = Some(i);
		}
	}
	s.doc.drawings.get_mut(id).unwrap().layers[li].frames = out.into_iter().map(|x| x.1).collect();
	keys::reordered(&mut s.doc, id, &name, &to);
	r
}
fn starts(s: &Session, id: Id<Drawing>, li: usize) -> Json {
	let l = &s.doc.drawings.get(id).unwrap().layers[li];
	json!({ "layer": l.name, "frames": l.frames.iter().map(|f| f.frame).collect::<Vec<_>>() })
}
fn all_starts(s: &Session, id: Id<Drawing>, v: impl Iterator<Item = usize>) -> Json {
	json!({ "layers": v.map(|li| starts(s, id, li)).collect::<Vec<_>>() })
}

pub fn register(r: &mut Registry) {
	r.add::<Insert, _, _>("frame.insert", "Insert Drawing", "Start a new drawing at this frame, empty or as a copy of the one before.", |s, a| {
		let w = Frames { object: a.object.clone(), layers: a.layers.clone(), ..Default::default() };
		let (id, v) = w.layers(s)?;
		let t = now(s);
		let kind = if a.kind.is_empty() { FrameKind::Keyframe } else { choice("kind", &a.kind)? };
		for li in &v {
			let l = &s.doc.drawings.get(id).unwrap().layers[*li];
			let f = a.frame.unwrap_or_else(|| eval::layer_time(l, t).round() as i32);
			rearrange(s, id, *li, |v| {
				let before = v.iter().rfind(|x| x.1.frame <= f).map(|x| x.1.clone());
				if a.shift != 0 {
					v.iter_mut().filter(|x| x.1.frame >= f).for_each(|x| x.1.frame += a.shift.max(0));
				}
				let here = v.iter().position(|x| x.1.frame == f);
				let made = match before {
					Some(b) if a.copy => DrawingFrame { frame: f, name: a.name.clone(), kind, selected: false, ..b },
					_ => DrawingFrame { frame: f, name: a.name.clone(), kind, ..Default::default() },
				};
				match here {
					// a drawing that is there is kept unless it is empty
					Some(i) if !v[i].1.strokes.is_empty() && !a.copy => {
						if !a.name.is_empty() {
							v[i].1.name = a.name.clone();
						}
					}
					Some(i) => v[i].1 = made,
					None => v.push((None, made)),
				}
			});
		}
		Ok(all_starts(s, id, v.into_iter()))
	})
	.keys(&["drawing:I"])
	.menu("Frame")
	.poll(has_drawing);

	r.add::<Frames, _, _>("frame.delete", "Delete Drawing", "Take drawings off the time line; the one before shows longer.", |s, a| {
		let (id, v) = a.find(s)?;
		let mut n = 0;
		for (li, f) in &v {
			n += f.len();
			rearrange(s, id, *li, |l| l.retain(|x| !f.contains(&x.0.unwrap())));
		}
		Ok(json!({ "deleted": n }))
	})
	.menu("Frame")
	.poll(has_drawing);
	r.add::<Frames, _, _>("frame.clear", "Clear Drawing", "Delete all strokes of a drawing but keep its place on the time line.", |s, a| {
		let (id, v) = a.find(s)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let mut n = 0;
		for (li, f) in &v {
			for i in f {
				n += d.layers[*li].frames[*i].strokes.len();
				d.layers[*li].frames[*i].strokes = Default::default();
			}
		}
		Ok(json!({ "strokes": n }))
	})
	.menu("Frame")
	.poll(has_drawing);

	r.add::<Move, _, _>("frame.duplicate", "Duplicate Drawing", "Copy the drawing that shows to the present frame, or to another one.", |s, a| {
		let (id, v) = a.which.find(s)?;
		let t = now(s);
		for (li, f) in &v {
			let l = &s.doc.drawings.get(id).unwrap().layers[*li];
			let first = l.frames[f[0]].frame;
			let taken = |x: i32| l.frames.iter().any(|f| f.frame == x);
			let mut to = a.to.unwrap_or_else(|| if a.by != 0 { first + a.by } else { eval::layer_time(l, t).round() as i32 });
			if a.to.is_none() && a.by == 0 {
				// on the drawing itself: the copy goes right behind it
				while taken(to) {
					to += 1;
				}
			}
			rearrange(s, id, *li, |l| {
				let c: Vec<DrawingFrame> = f.iter().map(|i| { let x = &l[*i].1; DrawingFrame { frame: x.frame - first + to, name: String::new(), ..x.clone() } }).collect();
				l.iter_mut().for_each(|x| x.1.selected = false);
				l.extend(c.into_iter().map(|x| (None, x)));
			});
		}
		Ok(all_starts(s, id, v.into_iter().map(|x| x.0)))
	})
	.keys(&["drawing:Shift+I"])
	.menu("Frame")
	.poll(has_drawing);
	r.add::<Move, _, _>("frame.move", "Move Drawing", "Shift drawings in time. One that lands on another replaces it.", |s, a| {
		let (id, v) = a.which.find(s)?;
		for (li, f) in &v {
			rearrange(s, id, *li, |l| {
				let by = a.to.map_or(a.by, |t| t - l[f[0]].1.frame);
				let moved: Tagged = f.iter().map(|i| { let (t, x) = l[*i].clone(); (if a.copy { None } else { t }, DrawingFrame { frame: x.frame + by, ..x }) }).collect();
				if !a.copy {
					l.retain(|x| !f.contains(&x.0.unwrap()));
				}
				l.extend(moved);
			});
		}
		Ok(all_starts(s, id, v.into_iter().map(|x| x.0)))
	})
	.menu("Frame")
	.poll(has_drawing);

	r.add::<Scale, _, _>("frame.scale", "Scale Drawings in Time", "Pull drawings apart in time or push them together about a frame. Every one keeps a frame of its own.", |s, a| {
		let (id, v) = a.which.find(s)?;
		if !(a.time.is_finite() && a.time > 0.0) {
			bail!("time has to be more than 0");
		}
		let t = a.pivot.unwrap_or(now(s));
		for (li, f) in &v {
			let c = eval::layer_time(&s.doc.drawings.get(id).unwrap().layers[*li], t);
			rearrange(s, id, *li, |l| {
				let (mut part, mut rest): (Tagged, Tagged) = std::mem::take(l).into_iter().partition(|x| f.contains(&x.0.unwrap()));
				let mut last = i32::MIN;
				for x in &mut part {
					x.1.frame = ((c + (x.1.frame as f64 - c) * a.time).round() as i32).max(last.saturating_add(1));
					last = x.1.frame;
				}
				rest.append(&mut part);
				*l = rest;
			});
		}
		Ok(all_starts(s, id, v.into_iter().map(|x| x.0)))
	})
	.menu("Frame")
	.drag(Drag::Factor("time"))
	.poll(has_drawing);

	r.add::<Hold, _, _>("frame.hold", "Hold Drawing", "Show drawings for so many frames; all that follow move along.", |s, a| {
		let (id, v) = a.which.find(s)?;
		if a.frames.is_none() && a.by == 0 {
			bail!("give frames, or by");
		}
		for (li, f) in &v {
			rearrange(s, id, *li, |l| {
				let old: Vec<i32> = l.iter().map(|x| x.1.frame).collect();
				let mut shift = 0;
				for i in 0..l.len() {
					l[i].1.frame += shift;
					if f.contains(&i) && i + 1 < l.len() {
						let len = old[i + 1] - old[i];
						shift += a.frames.unwrap_or(len + a.by).max(1) - len;
					}
				}
			});
		}
		Ok(all_starts(s, id, v.into_iter().map(|x| x.0)))
	})
	.menu("Frame")
	.wheel("by")
	.poll(has_drawing);
	r.add::<Exposure, _, _>("frame.exposure", "Set Exposure", "Even timing: every drawing shows for the same number of frames, for example on twos.", |s, a| {
		let w = Frames { which: if a.which.which.is_empty() && a.which.frame.is_none() { "all".into() } else { a.which.which.clone() }, ..a.which.clone() };
		let step = a.step.unwrap_or(2).max(1);
		let (id, v) = w.find(s)?;
		for (li, f) in &v {
			rearrange(s, id, *li, |l| {
				let (first, last) = (f[0], f[f.len() - 1]);
				let old_end = l.get(last + 1).map(|x| x.1.frame);
				let mut at = l[first].1.frame;
				for x in &mut l[first..=last] {
					x.1.frame = at;
					at += step;
				}
				if let Some(e) = old_end {
					l[last + 1..].iter_mut().for_each(|x| x.1.frame += at - e);
				}
			});
		}
		Ok(all_starts(s, id, v.into_iter().map(|x| x.0)))
	})
	.menu("Frame")
	.wheel("step")
	.poll(has_drawing);
	r.add::<Frames, _, _>("frame.reverse", "Reverse Drawings", "Play drawings in the opposite order.", |s, a| {
		let w = Frames { which: if a.which.is_empty() { "all".into() } else { a.which.clone() }, ..a };
		let (id, v) = w.find(s)?;
		for (li, f) in &v {
			rearrange(s, id, *li, |l| {
				let at: Vec<i32> = f.iter().map(|i| l[*i].1.frame).collect();
				f.iter().zip(at.into_iter().rev()).for_each(|(i, t)| l[*i].1.frame = t);
			});
		}
		Ok(all_starts(s, id, v.into_iter().map(|x| x.0)))
	})
	.menu("Frame")
	.poll(has_drawing);
	r.add::<Frames, _, _>("frame.clean", "Clean Up Drawings", "Delete drawings that look the same as the one before.", |s, a| {
		let w = Frames { which: "all".into(), ..a };
		let (id, v) = w.find(s)?;
		let mut n = 0;
		for (li, _) in &v {
			n += rearrange(s, id, *li, |l| {
				let look = |f: &DrawingFrame| f.strokes.iter().map(|s| Stroke { selected: false, point_selected: Default::default(), ..s.clone() }).collect::<Vec<_>>();
				let mut last: Option<Vec<Stroke>> = None;
				let before = l.len();
				l.retain(|x| {
					let k = look(&x.1);
					let keep = last.as_ref() != Some(&k) || !x.1.name.is_empty();
					last = Some(k);
					keep
				});
				before - l.len()
			});
		}
		Ok(json!({ "deleted": n }))
	})
	.menu("Frame")
	.poll(has_drawing);

	r.add::<Tween, _, _>("frame.tween", "Tween Drawings", "Let a drawing change into the next one without in-betweens; constant switches it off.", |s, a| {
		let (id, v) = a.which.find(s)?;
		let how: Interp = choice("tween", if a.tween.is_empty() { "sine" } else { &a.tween })?;
		let easing: Easing = if a.easing.is_empty() { if how == Interp::Linear || how == Interp::Constant { Easing::Auto } else { Easing::EaseInOut } } else { choice("easing", &a.easing)? };
		let d = s.doc.drawings.get_mut(id).unwrap();
		let mut n = 0;
		for (li, f) in &v {
			for i in f {
				let x = &mut d.layers[*li].frames[*i];
				(x.tween, x.easing) = (how, easing);
				n += 1;
			}
		}
		Ok(json!({ "drawings": n, "tween": how.as_str(), "easing": easing.as_str() }))
	})
	.menu("Frame")
	.poll(has_drawing);
	r.add::<Between, _, _>("frame.interpolate", "Insert In-Between", "Make the drawing between two others at this frame, or a run of them.", |s, a| {
		let (id, v) = a.which.find(s)?;
		let t = now(s);
		let how = match a.match_by.as_str() {
			"" | "auto" => tween::Match::Auto,
			"order" => tween::Match::Order,
			"likeness" => tween::Match::Likeness,
			m => bail!("match_by: '{m}' is not one of auto, order, likeness"),
		};
		let ease = if a.ease.is_empty() { "linear" } else if tween::CURVES.contains(&a.ease.as_str()) { a.ease.as_str() } else { bail!("ease: '{}' is not one of {}", a.ease, tween::CURVES.join(", ")) };
		let mut n = 0;
		for (li, f) in &v {
			for i in f.iter().rev() {
				let l = &s.doc.drawings.get(id).unwrap().layers[*li];
				let Some(next) = l.frames.get(i + 1) else {
					if f.len() == 1 {
						bail!("there is no later drawing to go to");
					}
					continue;
				};
				let (x, y) = (&l.frames[*i], next);
				let (from, to) = (x.frame, y.frame);
				let u = eval::layer_time(l, t).round() as i32;
				let places: Vec<(i32, f32)> = if a.step > 0 {
					(1..).map(|k| from + k * a.step).take_while(|f| *f < to).map(|f| (f, (f - from) as f32 / (to - from) as f32)).collect()
				} else {
					let at = if u > from && u < to { u } else { (from + to) / 2 };
					if at <= from {
						bail!("there is no free frame between the two drawings");
					}
					vec![(at, a.factor.unwrap_or((at - from) as f32 / (to - from) as f32))]
				};
				let pick = |v: &[Stroke]| if a.selected { v.iter().filter(|s| s.selected).cloned().collect::<Vec<_>>() } else { v.to_vec() };
				let (p, q) = (pick(&x.strokes), pick(&y.strokes));
				let rest: Vec<Stroke> = if a.selected { x.strokes.iter().filter(|s| !s.selected).cloned().collect() } else { Vec::new() };
				let made: Vec<DrawingFrame> = places
					.iter()
					.map(|(f, k)| DrawingFrame { frame: *f, kind: FrameKind::Breakdown, strokes: rest.iter().cloned().chain(tween::blend(&p, &q, if a.factor.is_some() && a.step <= 0 { *k } else { tween::curve(ease, *k) }, how)).collect::<Vec<_>>().into(), ..Default::default() })
					.collect();
				n += made.len();
				rearrange(s, id, *li, |l| {
					l[*i].1.tween = Interp::Constant;
					l.extend(made.into_iter().map(|x| (None, x)));
				});
			}
		}
		Ok(json!({ "made": n }))
	})
	.keys(&["drawing:Shift+E"])
	.menu("Frame")
	.drag(Drag::Factor("factor"))
	.poll(has_drawing);

	r.add::<Rename, _, _>("frame.name", "Name Drawing", "Name a drawing so that cues can call it up, such as a mouth shape, or mark its kind.", |s, a| {
		let (id, v) = a.which.find(s)?;
		let kind = if a.kind.is_empty() { None } else { Some(choice::<FrameKind>("kind", &a.kind)?) };
		let d = s.doc.drawings.get_mut(id).unwrap();
		for (li, f) in &v {
			for i in f {
				let x = &mut d.layers[*li].frames[*i];
				if kind.is_none() || !a.name.is_empty() {
					x.name = a.name.clone();
				}
				x.kind = kind.unwrap_or(x.kind);
			}
		}
		Ok(json!({ "drawings": v.iter().map(|x| x.1.len()).sum::<usize>() }))
	})
	.menu("Frame")
	.poll(has_drawing);
	r.add::<Select, _, _>("frame.select", "Select Drawings", "Select drawings on the time line for commands with which: selected.", |s, a| {
		let (id, layers) = a.which.layers(s)?;
		let t = now(s);
		let d = s.doc.drawings.get_mut(id).unwrap();
		let mut n = 0;
		for li in layers {
			let l = &mut d.layers[li];
			let here = frame_of(l, a.which.frame, t);
			for i in 0..l.frames.len() {
				let f = &mut l.frames[i];
				let hit = a.range.map_or(Some(i) == here, |r| (r[0]..=r[1]).contains(&f.frame));
				f.selected = match a.action.as_str() {
					"" | "set" => hit,
					"add" => f.selected || hit,
					"remove" => f.selected && !hit,
					"all" => true,
					"none" => false,
					"invert" => !f.selected,
					x => bail!("action: '{x}' is not one of set, add, remove, all, none, invert"),
				};
				n += f.selected as usize;
			}
		}
		Ok(json!({ "selected": n }))
	})
	.poll(has_drawing);

	r.add::<Frames, _, _>("frame.copy", "Copy Drawings", "Copy whole drawings for frame.paste, of one layer or of several.", |s, a| {
		let (id, v) = a.find(s)?;
		let l = &s.doc.drawings.get(id).unwrap().layers;
		let first = v.iter().map(|(li, f)| l[*li].frames[f[0]].frame).min().unwrap();
		let c = Clip(v.iter().map(|(li, f)| (l[*li].name.clone(), f.iter().map(|i| (l[*li].frames[*i].frame - first, l[*li].frames[*i].clone())).collect())).collect());
		let n: usize = c.0.iter().map(|x| x.1.len()).sum();
		let names: Vec<&str> = v.iter().map(|(li, _)| l[*li].name.as_str()).collect();
		let r = json!({ "copied": n, "layers": names });
		s.set_ext(c);
		Ok(r)
	})
	.menu("Frame")
	.poll(has_drawing)
	.no_undo();
	r.add::<Paste, _, _>("frame.paste", "Paste Drawings", "Put copied drawings on the time line, from the present frame on.", |s, a| {
		let c = s.ext::<Clip>().0.clone();
		if c.is_empty() {
			bail!("nothing was copied; use frame.copy first");
		}
		let (_, id) = drawing_of(s, &a.object)?;
		let d = s.doc.drawings.get(id).unwrap();
		if c.len() > 1 && !a.layer.is_empty() {
			bail!("drawings of {} layers were copied, they go to layers of the same names; leave out `layer`", c.len());
		}
		let mut to = Vec::new();
		for (n, _) in &c {
			to.push(writable(d, if c.len() > 1 { n } else { &a.layer })?);
		}
		let at = a.frame.unwrap_or_else(|| eval::layer_time(&d.layers[to[0]], now(s)).round() as i32);
		for (li, (_, l)) in to.iter().zip(c) {
			rearrange(s, id, *li, |v| v.extend(l.into_iter().map(|(o, f)| (None, DrawingFrame { frame: at + o, ..f }))));
		}
		Ok(if let [li] = to[..] { starts(s, id, li) } else { all_starts(s, id, to.into_iter()) })
	})
	.menu("Frame")
	.poll(has_drawing);
	r.add::<Jump, _, _>("frame.jump", "Next Drawing", "Go to the next or the former drawing of the active layer.", |s, a| {
		let (_, id) = drawing_of(s, &a.object)?;
		let d = s.doc.drawings.get(id).unwrap();
		let l = &d.layers[layer_of(d, "")?];
		let t = eval::layer_time(l, now(s)).round() as i32;
		let to = if a.back { l.frames.iter().rev().map(|f| f.frame).find(|f| *f < t) } else { l.frames.iter().map(|f| f.frame).find(|f| *f > t) };
		let Some(to) = to else { bail!("there is no {} drawing", if a.back { "earlier" } else { "later" }) };
		s.doc.active_scene_mut().frame += (to - t) as f64;
		Ok(json!({ "frame": now(s) }))
	})
	.menu("Frame")
	.poll(has_drawing)
	.no_undo();
}
