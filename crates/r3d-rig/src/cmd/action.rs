//! Actions as a whole.
use super::{action_named, block};
use crate::keys;
use anyhow::{Result, anyhow, bail};
use r3d_anim::{curve, edit};
use r3d_core::*;
use serde_json::json;

params! {
	New {
		/// Name of the action. Default: that of the datablock with `Action` behind it
		name: String,
		/// Datablock that gets it: `objects/Cube`, `materials/Steel`. Default: the active object
		path: String,
	}
	Assign {
		/// Action by name; `-` takes the action away
		action: String,
		/// Datablocks: `objects/Cube`, or object names. Default: the active object
		paths: Vec<String>,
	}
	Copy {
		/// Action by name. Default: that of the active object
		action: String,
		/// Name of the copy
		name: String,
		/// Datablock that gets the copy. Default: the active object, when the action was its own
		path: String,
	}
	Of {
		/// Datablock. Default: the active object
		path: String,
	}
	Push {
		/// Datablock. Default: the active object
		path: String,
		/// Name of the new track
		track: String,
		/// Keep the action for later without playing it
		stash: bool,
	}
	Split {
		/// Action by name. Default: that of the active object
		action: String,
		/// Frame of the cut. Default: the present one
		frame: Option<f64>,
	}
	Crop {
		/// Action by name. Default: that of the active object
		action: String,
		/// First frame to keep
		from: f64,
		/// Last frame to keep
		to: f64,
		/// Move the rest so that it starts at this frame
		start: Option<f64>,
	}
	Flip {
		/// Action by name. Default: that of the active object
		action: String,
		/// Name of the mirrored copy; empty = change the action itself
		name: String,
		/// Half the length later, which turns a one-sided step into a walk
		offset: f64,
	}
	Merge {
		/// Action that gets the curves
		into: String,
		/// Actions whose curves are copied into it; curves for the same property are laid over each other
		from: Vec<String>,
	}
}
fn of_active(s: &Session, name: &str) -> Result<Id<Action>> {
	if !name.is_empty() {
		return action_named(s, name);
	}
	let o = s.doc.objects.get(s.active()?).unwrap();
	Some(o.anim.action).filter(|a| s.doc.actions.get(*a).is_some()).ok_or_else(|| anyhow!("'{}' has no action", o.name))
}
/// Name for a strip that no other strip of the datablock has.
pub fn strip_name(a: &AnimData, want: &str) -> String {
	fn all<'a>(l: &'a [NlaStrip], out: &mut Vec<&'a str>) {
		for s in l {
			out.push(&s.name);
			all(&s.strips, out);
		}
	}
	let mut n = Vec::new();
	a.nla.iter().for_each(|t| all(&t.strips, &mut n));
	crate::names::unique(want, |x| n.contains(&x))
}
pub fn strip_of(doc: &Document, a: Id<Action>, start: Option<f64>) -> NlaStrip {
	let x = doc.actions.get(a).unwrap();
	let (p, q) = x.range().unwrap_or((1.0, 2.0));
	let q = if q > p { q } else { p + 1.0 };
	let start = start.unwrap_or(p);
	NlaStrip { name: x.name.clone(), action: a, action_start: p, action_end: q, start, end: start + q - p, ..Default::default() }
}

pub fn register(r: &mut Registry) {
	r.add::<New, _, _>("action.new", "New Action", "Make an empty action and give it to a datablock. Its old action stays in the project.", |s, a| {
		let of = block(s, &a.path)?;
		let name = if a.name.is_empty() { format!("{}Action", s.doc.name_of(of).unwrap_or("")) } else { a.name };
		let id = s.doc.actions.add(Action { name, ..Default::default() });
		s.doc.anim_mut(of).unwrap().action = id;
		Ok(json!({ "action": s.doc.actions.get(id).unwrap().name }))
	})
	.menu("Animation/Action");
	r.add::<Assign, _, _>("action.assign", "Assign Action", "Play an action on datablocks, or take it away with `-`.", |s, a| {
		let id = if a.action == "-" { Id::NONE } else { action_named(s, &a.action)? };
		let l = if a.paths.is_empty() { vec![block(s, "")?] } else { a.paths.iter().map(|p| block(s, p)).collect::<Result<_>>()? };
		for r in &l {
			let x = s.doc.anim_mut(*r).unwrap();
			if x.tweak.is_some() {
				bail!("leave tweak mode first (nla.tweak)");
			}
			x.action = id;
		}
		keys::refresh(&mut s.doc, l.iter().copied());
		Ok(json!({ "datablocks": l.len() }))
	})
	.menu("Animation/Action");
	r.add::<Copy, _, _>("action.duplicate", "Duplicate Action", "Copy an action, so that changes to the copy leave the original alone.", |s, a| {
		let old = of_active(s, &a.action)?;
		let mut x = s.doc.actions.get(old).unwrap().clone();
		if !a.name.is_empty() {
			x.name = a.name;
		}
		let new = s.doc.actions.add(x);
		let to = if a.path.is_empty() { s.active().ok().map(DataRef::from).filter(|r| s.doc.anim(*r).is_some_and(|x| x.action == old)) } else { Some(block(s, &a.path)?) };
		if let Some(r) = to {
			s.doc.anim_mut(r).unwrap().action = new;
		}
		Ok(json!({ "action": s.doc.actions.get(new).unwrap().name }))
	})
	.menu("Animation/Action");
	r.add::<Push, _, _>("action.push_down", "Push Down Action", "Turn the active action into a strip on a new track, so that the next action can be laid over it.", |s, a| {
		let of = block(s, &a.path)?;
		let an = s.doc.anim(of).unwrap();
		if an.tweak.is_some() {
			bail!("leave tweak mode first (nla.tweak)");
		}
		if s.doc.actions.get(an.action).is_none() {
			bail!("'{}' has no active action", s.doc.name_of(of).unwrap_or(""));
		}
		let mut st = strip_of(&s.doc, an.action, None);
		st.name = strip_name(an, &st.name);
		let want = if a.track.is_empty() { if a.stash { "Stash" } else { "Track" } } else { &a.track };
		let track = crate::names::unique(want, |n| an.nla.iter().any(|t| t.name == n));
		let name = st.name.clone();
		let x = s.doc.anim_mut(of).unwrap();
		x.nla.push(NlaTrack { name: track.clone(), mute: a.stash, strips: vec![st], ..Default::default() });
		x.action = Id::NONE;
		Ok(json!({ "track": track, "strip": name }))
	})
	.menu("Animation/Action");
	r.add::<Of, _, _>("action.unlink", "Unlink Action", "Take the action away from a datablock; it stays in the project.", |s, a| {
		let of = block(s, &a.path)?;
		s.doc.anim_mut(of).unwrap().action = Id::NONE;
		Ok(())
	});
	r.add::<Split, _, _>("action.split", "Split Action", "Cut an action in two at a frame. Both halves have a key at the cut.", |s, a| {
		let id = of_active(s, &a.action)?;
		let f = a.frame.unwrap_or(s.doc.active_scene().frame);
		let x = s.doc.actions.get_mut(id).unwrap();
		let (p, q) = x.range().ok_or_else(|| anyhow!("the action is empty"))?;
		if f <= p || f >= q {
			bail!("frame {f} is not inside the action, which goes from {p} to {q}");
		}
		let mut second = x.clone();
		for (c, d) in x.curves.iter_mut().zip(&mut second.curves) {
			edit::trim(c, f64::NEG_INFINITY, f);
			edit::trim(d, f, f64::INFINITY);
		}
		if x.use_range {
			(x.frame_end, second.frame_start) = (f, f);
		}
		let n = s.doc.actions.add(second);
		Ok(json!({ "action": s.doc.actions.get(n).unwrap().name }))
	})
	.menu("Animation/Action");
	r.add::<Crop, _, _>("action.crop", "Crop Action", "Keep only a range of frames.", |s, a| {
		if a.to <= a.from {
			bail!("`to` has to be later than `from`");
		}
		let id = of_active(s, &a.action)?;
		let d = a.start.map_or(0.0, |x| x - a.from);
		let x = s.doc.actions.get_mut(id).unwrap();
		for c in &mut x.curves {
			edit::trim(c, a.from, a.to);
			c.keys.iter_mut().for_each(|k| k.frame += d);
			if let Some(v) = &mut c.samples {
				v.grid.make_mut().iter_mut().for_each(|t| *t += d);
			}
			curve::update_handles(c);
		}
		if x.use_range {
			(x.frame_start, x.frame_end) = (a.from + d, a.to + d);
		}
		Ok(())
	})
	.menu("Animation/Action");
	r.add::<Flip, _, _>("action.flip", "Flip Action", "Mirror a character's action: left becomes right.", |s, a| {
		let id = of_active(s, &a.action)?;
		let mut x = s.doc.actions.get(id).unwrap().clone();
		for c in &mut x.curves {
			super::anim::flip_curve(&mut c.path, &mut c.keys);
			c.keys.iter_mut().for_each(|k| k.frame += a.offset);
			if !c.group.is_empty() {
				c.group = crate::names::flip(&c.group);
			}
		}
		if a.name.is_empty() {
			*s.doc.actions.get_mut(id).unwrap() = x;
			return Ok(json!({ "action": s.doc.actions.get(id).unwrap().name }));
		}
		let n = s.doc.actions.add(Action { name: a.name, ..x });
		Ok(json!({ "action": s.doc.actions.get(n).unwrap().name }))
	})
	.menu("Animation/Action");
	r.add::<Merge, _, _>("action.merge", "Merge Actions", "Copy the curves of actions into one.", |s, a| {
		let to = action_named(s, &a.into)?;
		let mut n = 0;
		for f in &a.from {
			let x = s.doc.actions.arc(action_named(s, f)?).unwrap();
			let t = s.doc.actions.get_mut(to).unwrap();
			for c in &x.curves {
				if let Some(o) = t.curves.iter_mut().find(|o| o.path == c.path) {
					for k in &c.keys {
						let i = edit::insert(o, k.frame, k.value, None);
						o.keys[i] = Keyframe { frame: o.keys[i].frame, ..k.clone() };
					}
					curve::update_handles(o);
				} else {
					t.curves.push(c.clone());
				}
				n += 1;
			}
		}
		Ok(json!({ "curves": n }))
	});
	r.add::<NoParams, _, _>("action.list", "List Actions", "All actions with their range and who plays them.", |s, _| {
		let d = &s.doc;
		let users = d.animated();
		Ok(json!(d.actions.iter().map(|(id, a)| {
			let by: Vec<String> = users.iter().filter(|r| { let x = d.anim(**r).unwrap(); x.action == id || x.nla.iter().any(|t| uses(&t.strips, id)) }).map(|r| d.path_of(*r)).collect();
			json!({ "name": a.name, "range": a.range().map(|r| [r.0, r.1]), "curves": a.curves.len(), "users": by })
		}).collect::<Vec<_>>()))
	})
	.no_undo();
}
fn uses(l: &[NlaStrip], a: Id<Action>) -> bool {
	l.iter().any(|s| s.action == a || uses(&s.strips, a))
}
