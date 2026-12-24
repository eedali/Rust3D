//! Moving, trimming, cutting, deleting, copying.
use super::*;
use crate::seq::time::Timing;
use r3d_core::FCurve;
use r3d_core::command::Drag;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Move {
	#[serde(flatten)]
	which: Which,
	/// Frames to the right, negative = to the left
	frames: f64,
	/// Channels up, negative = down
	channels: i32,
	/// Put the beginning of the first one at this frame instead
	to: Option<f64>,
	/// Put the lowest one on this channel instead
	channel: Option<i32>,
	/// What happens when something is there already
	overlap: Overlap,
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Edge {
	/// The edges that are selected; without any, the right one
	#[default]
	Selected,
	Left,
	Right,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Trim {
	#[serde(flatten)]
	which: Which,
	/// Which edge moves
	edge: Edge,
	/// Frames to the right, negative = to the left
	frames: f64,
	/// Move the edge to this frame instead
	to: Option<f64>,
	/// Everything after it moves along, so that no gap comes up and nothing is in the way
	ripple: bool,
	/// The strip next to it gives or takes what this one gets: only the cut moves
	roll: bool,
	/// Allow more than the file has; its first or last picture stays
	beyond: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Shift {
	#[serde(flatten)]
	which: Which,
	/// Frames; positive = a later part of the film
	frames: f64,
	/// Allow more than the file has
	beyond: bool,
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Keep {
	/// Select what is right of the cut
	#[default]
	Right,
	Left,
	Both,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Split {
	/// Names of strips, * and ? stand for anything; empty = the selected ones, or everything at the frame when none is selected there
	strips: Vec<String>,
	/// Where; default: the current frame
	frame: Option<f64>,
	/// Several places at once
	frames: Vec<f64>,
	/// At every marker inside
	markers: bool,
	/// What is on the other side cannot be brought back by trimming
	hard: bool,
	/// Which parts are selected afterwards
	select: Keep,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Delete {
	#[serde(flatten)]
	which: Which,
	/// Close the gap: everything after it moves to the left
	ripple: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Duplicate {
	#[serde(flatten)]
	which: Which,
	/// Frames to the right; default: right behind them
	frames: Option<f64>,
	/// Channels up
	channels: i32,
	/// How often
	count: Option<i32>,
	/// What happens when something is there already
	overlap: Overlap,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Paste {
	/// First frame; default: the current frame
	frame: Option<f64>,
	/// What happens when something is there already; default: they go up to a free channel
	overlap: Option<Overlap>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Gaps {
	/// Where to begin; default: the current frame
	frame: Option<f64>,
	/// All gaps from there on instead of the first
	all: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Insert {
	/// Where; default: the current frame
	frame: Option<f64>,
	/// How many frames
	length: f64,
	/// Cut strips that show there; otherwise they stay
	cut: bool,
}
impl Default for Insert {
	fn default() -> Self {
		Insert { frame: None, length: 24.0, cut: false }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Snap {
	#[serde(flatten)]
	which: Which,
	/// Default: the current frame
	frame: Option<f64>,
	/// Their ends instead of their beginnings
	end: bool,
	/// Every strip by itself; otherwise the first one, and the others keep their distance
	each: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Swap {
	#[serde(flatten)]
	which: Which,
	/// With the strip before it instead of the one after it
	left: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Toggle {
	#[serde(flatten)]
	which: Which,
	/// Default: the other way round
	on: Option<bool>,
	/// Everything else instead of these
	others: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Channel {
	/// Counted from 1 at the bottom
	channel: i32,
	name: Option<String>,
	mute: Option<bool>,
	lock: Option<bool>,
	/// Loudness of all sounds in it
	volume: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Named {
	/// Name of the strip; default: the active one
	strip: String,
	/// New name
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Meta {
	/// Name of the meta strip; empty = the active one; "-" = out of the one that is open
	strip: String,
}
#[derive(Default)]
struct Clip {
	strips: Vec<Strip>,
	curves: Vec<FCurve>,
}

fn end(s: &mut Session, b: Board, l: &[usize]) -> Done {
	let d = done(&b, l);
	b.finish(&mut s.doc);
	d
}
fn find_all(b: &Board, n: &[String]) -> Vec<usize> {
	n.iter().filter_map(|n| b.find(n)).collect()
}
/// Strips on the same channel: the one before and the one after.
fn beside(b: &Board, i: usize, after: bool) -> Option<usize> {
	let s = &b.list[i];
	let l = (0..b.list.len()).filter(|j| { let o = &b.list[*j]; *j != i && o.channel == s.channel && o.meta == s.meta && if after { o.start >= s.end() - SAME } else { o.end() <= s.start + SAME } });
	if after { l.min_by(|a, c| b.list[*a].start.total_cmp(&b.list[*c].start)) } else { l.max_by(|a, c| b.list[*a].end().total_cmp(&b.list[*c].end())) }
}
fn trim(s: &mut Session, a: Trim) -> Result<Done> {
	let (mut b, l) = a.which.open(s)?;
	let any = l.iter().any(|i| b.list[*i].selected_left || b.list[*i].selected_right);
	let mut moved = Vec::new();
	let mut later: Vec<(String, f64, f64)> = Vec::new();
	for i in l {
		if b.list[i].sources.iter().any(|n| !n.is_empty()) && inputs(&b.list[i].kind) == Some(1) {
			// it is as long as what it works on
			continue;
		}
		let q = &b.list[i];
		let (left, right) = match a.edge {
			Edge::Left => (true, false),
			Edge::Right => (false, true),
			Edge::Selected if any => (q.selected_left, q.selected_right),
			Edge::Selected => (false, true),
		};
		for (go, left) in [(left, true), (right, false)] {
			if !go {
				continue;
			}
			let q = &b.list[i];
			let edge = if left { q.start } else { q.end() };
			let mut to = whole(a.to.unwrap_or(edge + a.frames));
			let next = beside(&b, i, !left).filter(|j| { let o = &b.list[*j]; !b.is_locked(o) });
			if a.roll {
				let Some(j) = next.filter(|j| (if left { b.list[*j].end() } else { b.list[*j].start } - edge).abs() < 0.5) else {
					bail!("{} has no strip right {} it", b.list[i].name, if left { "before" } else { "after" });
				};
				// both have to be able to go there
				let (x, y) = if left { (j, i) } else { (i, j) };
				let far = if a.beyond { (f64::NEG_INFINITY, f64::INFINITY) } else { (b.list[y].start + crate::seq::edit::reach(&b.list[y]).0, b.list[x].start + crate::seq::edit::reach(&b.list[x]).1) };
				to = to.min(far.1.max(edge)).max(far.0.min(edge)).max(b.list[x].start + 1.0).min(b.list[y].end() - 1.0);
				b.trim(x, false, to, true);
				b.trim(y, true, to, true);
				moved.extend([x, y]);
				continue;
			}
			if !a.ripple {
				// a strip stops at its neighbour
				if let Some(j) = next {
					let o = &b.list[j];
					to = if left { to.max(o.end().min(edge)) } else { to.min(o.start.max(edge)) };
				}
			}
			let (from, was) = (b.list[i].start, b.list[i].end());
			let by = b.trim(i, left, to, a.beyond);
			if a.ripple && by != 0.0 {
				if left {
					// the beginning stays where it is, the rest comes closer
					b.shift(i, from - b.list[i].start);
				}
				later.push((b.list[i].meta.clone(), was, if left { -by } else { by }));
			}
			moved.push(i);
		}
	}
	if moved.is_empty() {
		bail!("effects are as long as the strips they work on; trim those");
	}
	// linked strips that were trimmed alike push the others only once
	later.sort_by(|x, y| y.1.total_cmp(&x.1));
	later.dedup_by(|x, y| x.0 == y.0 && (x.1 - y.1).abs() < SAME && (x.2 - y.2).abs() < SAME);
	for (m, at, by) in later {
		b.ripple(&m, at, by, &moved);
	}
	moved.dedup();
	Ok(end(s, b, &moved))
}
fn move_(s: &mut Session, a: Move) -> Result<Done> {
	let (mut b, l) = a.which.open(s)?;
	let names: Vec<String> = l.iter().map(|i| b.list[*i].name.clone()).collect();
	// effects follow what they work on
	let free: Vec<usize> = l.iter().copied().filter(|i| { let q = &b.list[*i]; q.sources.is_empty() || transition(&q.kind) && !q.sources.iter().any(|n| names.contains(n)) }).collect();
	let (from, _) = b.span(if free.is_empty() { &l } else { &free });
	let by = whole(a.to.map_or(a.frames, |t| t - from));
	let low = l.iter().map(|i| b.list[*i].channel).min().unwrap_or(1);
	let up = a.channel.map_or(a.channels, |c| c - low).max(1 - low);
	free.iter().for_each(|i| b.shift(*i, by));
	l.iter().for_each(|i| b.list[*i].channel += up);
	b.settle();
	b.room(&l, a.overlap);
	let l = find_all(&b, &names);
	Ok(end(s, b, &l))
}

pub fn register(r: &mut Registry) {
	r.add::<Move, _, _>("strip.move", "Move Strips", "Move strips in time and between channels, with their keys. Effects follow what they work on.", move_).keys(&["sequencer:G"]).menu("Sequencer/Strip").drag(Drag::Length("frames")).poll(has_strips);
	r.add::<Trim, _, _>("strip.trim", "Trim Strips", "Move an edge of strips: show more or less of the source, while what shows at any other moment stays. ripple moves everything after it along, roll moves the cut between two strips.", trim).menu("Sequencer/Strip").drag(Drag::Length("frames")).poll(has_strips);
	r.add::<Shift, _, _>("strip.slip", "Slip Strips", "Show an earlier or later part of the source in the same place.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let mut n = Vec::new();
		for i in l {
			let q = &mut b.list[i];
			if !timed(&q.kind) && q.kind != "drawing" {
				continue;
			}
			let by = if a.beyond {
				a.frames
			} else {
				let (lo, hi) = crate::seq::edit::reach(q);
				// in frames of the timeline: what is left before the beginning and after the end
				let (before, after) = (-lo.min(0.0), (hi - q.length).max(0.0));
				a.frames.clamp(-before, after)
			};
			if q.retime.is_empty() {
				q.offset = whole(q.offset + by * q.speed);
			} else {
				let v = Timing::new(q).speed(q.length * 0.5);
				q.retime.iter_mut().for_each(|k| k.source += by * v);
			}
			n.push(i);
		}
		if n.is_empty() {
			bail!("only films, numbered pictures, sounds, scenes and metas can be slipped");
		}
		Ok(end(s, b, &n))
	})
	.keys(&["sequencer:S"])
	.menu("Sequencer/Strip")
	.drag(Drag::Length("frames"))
	.poll(has_strips);
	r.add::<Shift, _, _>("strip.slide", "Slide Strips", "Move strips between their neighbours, which give and take what is needed.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let mut n = Vec::new();
		for i in &l {
			let near = |j: Option<usize>, at: f64, left: bool, b: &Board| j.filter(|j| (if left { b.list[*j].end() } else { b.list[*j].start } - at).abs() < 0.5 && !l.contains(j) && !b.is_locked(&b.list[*j]));
			let (x, y) = (near(beside(&b, *i, false), b.list[*i].start, true, &b), near(beside(&b, *i, true), b.list[*i].end(), false, &b));
			let mut by = whole(a.frames);
			let far = |j: usize| if a.beyond { (f64::NEG_INFINITY, f64::INFINITY) } else { crate::seq::edit::reach(&b.list[j]) };
			if let Some(j) = x {
				by = by.max(1.0 - b.list[j].length).min((far(j).1 - b.list[j].length).max(0.0));
			}
			if let Some(j) = y {
				by = by.min(b.list[j].length - 1.0).max(far(j).0.min(0.0));
			}
			b.shift(*i, by);
			if let Some(j) = x {
				let to = b.list[*i].start;
				b.trim(j, false, to, true);
			}
			if let Some(j) = y {
				let to = b.list[*i].end();
				b.trim(j, true, to, true);
			}
			n.push(*i);
		}
		let names: Vec<String> = n.iter().map(|i| b.list[*i].name.clone()).collect();
		b.settle();
		b.room(&n, Overlap::Shuffle);
		let n = find_all(&b, &names);
		Ok(end(s, b, &n))
	})
	.menu("Sequencer/Strip")
	.drag(Drag::Length("frames"))
	.poll(has_strips);
	r.add::<Split, _, _>("strip.split", "Split Strips", "Cut strips in two at the current frame, at any frames, or at the markers. A soft cut can be opened again by trimming, a hard one not.", |s, a| {
		let sc = s.doc.active_scene();
		let mut at: Vec<f64> = a.frames.clone();
		at.extend(a.frame);
		if a.markers {
			at.extend(sc.markers.iter().map(|m| m.frame));
		}
		if at.is_empty() {
			at.push(sc.frame);
		}
		at.sort_by(f64::total_cmp);
		let inside = |x: &Strip| at.iter().any(|f| *f > x.start + SAME && *f < x.end() - SAME);
		let mut b = Board::new(&s.doc);
		let mut names: Vec<String> = Vec::new();
		if a.strips.is_empty() {
			let l: Vec<&Strip> = b.list.iter().filter(|x| x.meta == sc.open_meta && inside(x) && !b.is_locked(x)).collect();
			let some = l.iter().any(|x| x.selected);
			names.extend(l.iter().filter(|x| x.selected || !some).map(|x| x.name.clone()));
		} else {
			names.extend(Which { strips: a.strips.clone() }.open(s)?.1.iter().map(|i| b.list[*i].name.clone()));
		}
		let mut cuts: Vec<(String, String)> = Vec::new();
		let mut todo = names.clone();
		for f in &at {
			let l = find_all(&b, &todo);
			let n = b.split(&l, *f, a.hard);
			todo.extend(n.iter().map(|n| n.1.clone()));
			cuts.extend(n);
		}
		if cuts.is_empty() {
			bail!("nothing to cut: no strip runs through frame {}", at[0]);
		}
		let keep: Vec<&String> = cuts.iter().flat_map(|(l, r)| match a.select { Keep::Right => vec![r], Keep::Left => vec![l], Keep::Both => vec![l, r] }).collect();
		let l: Vec<usize> = (0..b.list.len()).filter(|i| keep.contains(&&b.list[*i].name)).collect();
		b.select(&l);
		if let Some(n) = keep.first().filter(|_| a.select != Keep::Left) {
			s.doc.active_scene_mut().active_strip.clone_from(n);
		}
		b.finish(&mut s.doc);
		Ok(json!({ "cuts": cuts.iter().map(|c| json!({ "left": c.0, "right": c.1 })).collect::<Vec<_>>() }))
	})
	.keys(&["sequencer:K"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Delete, _, _>("strip.delete", "Delete Strips", "Remove strips and the effects on them. The files stay.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let meta = b.list[l[0]].meta.clone();
		let mut spans: Vec<(f64, f64)> = l.iter().filter(|i| b.list[**i].sources.is_empty()).map(|i| (b.list[*i].start, b.list[*i].end())).collect();
		let gone = b.remove(&l);
		if a.ripple {
			spans.sort_by(|x, y| x.0.total_cmp(&y.0));
			let mut one: Vec<(f64, f64)> = Vec::new();
			for (p, q) in spans {
				match one.last_mut() {
					Some(o) if p <= o.1 + SAME => o.1 = o.1.max(q),
					_ => one.push((p, q)),
				}
			}
			one.iter().rev().for_each(|(p, q)| b.ripple(&meta, *q, p - q, &[]));
		}
		b.finish(&mut s.doc);
		Ok(json!({ "deleted": gone }))
	})
	.keys(&["sequencer:X"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Duplicate, _, _>("strip.duplicate", "Duplicate Strips", "Copy strips with their settings and keys.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let (from, to) = b.span(&l);
		let step = a.frames.unwrap_or(to - from);
		let mut names = Vec::new();
		for k in 1..=a.count.unwrap_or(1).clamp(1, 1000) {
			let n: Vec<usize> = b.copy(&l, step * k as f64).into_iter().flatten().collect();
			if n.is_empty() {
				bail!("an effect can only be copied together with the strips it works on");
			}
			n.iter().for_each(|i| b.list[*i].channel = (b.list[*i].channel + a.channels * k).max(1));
			let m: Vec<String> = n.iter().map(|i| b.list[*i].name.clone()).collect();
			b.room(&n, a.overlap);
			names.extend(m);
		}
		let l = find_all(&b, &names);
		b.select(&l);
		let d = end(s, b, &l);
		if let Some(n) = d.strips.first() {
			s.doc.active_scene_mut().active_strip.clone_from(n);
		}
		Ok(d)
	})
	.keys(&["sequencer:Shift+D"])
	.menu("Sequencer/Strip")
	.drag(Drag::Length("frames"))
	.poll(has_strips);
	r.add::<Which, _, _>("strip.copy", "Copy Strips", "Remember strips with their keys, to paste them at another frame, in another scene or project.", |s, a| {
		let l = a.find(s)?;
		let b = Board::new(&s.doc);
		let mut all: Vec<usize> = l.iter().flat_map(|i| b.tree(*i)).collect();
		all.sort_unstable();
		all.dedup();
		let strips: Vec<Strip> = all.iter().map(|i| b.list[*i].clone()).collect();
		let has = |c: &FCurve| { let p = r3d_core::reflect::split(&c.path); p.len() > 2 && p[0] == "strips" && strips.iter().any(|s| s.name == p[1]) };
		let curves = s.doc.actions.get(s.doc.active_scene().anim.action).map(|a| a.curves.iter().filter(|c| has(c)).cloned().collect()).unwrap_or_default();
		let d = done(&b, &l);
		*s.ext::<Clip>() = Clip { strips, curves };
		Ok(d)
	})
	.keys(&["sequencer:Ctrl+C"])
	.menu("Sequencer/Strip")
	.no_undo()
	.poll(has_strips);
	r.add::<Paste, _, _>("strip.paste", "Paste Strips", "Put copied strips at the current frame.", |s, a| {
		let c = s.ext::<Clip>();
		if c.strips.is_empty() {
			bail!("copy strips first");
		}
		let (mut strips, curves) = (c.strips.clone(), c.curves.clone());
		let mut b = Board::new(&s.doc);
		let sc = s.doc.active_scene();
		let inside: Vec<String> = strips.iter().map(|s| s.name.clone()).collect();
		let outer = |x: &Strip| !inside.contains(&x.meta);
		let from = strips.iter().filter(|x| outer(x)).map(|x| x.start).fold(f64::INFINITY, f64::min);
		let by = whole(a.frame.unwrap_or(sc.frame) - from);
		let mut names: BTreeMap<String, String> = BTreeMap::new();
		for x in &mut strips {
			let out = outer(x);
			let n = b.name(&x.name);
			names.insert(std::mem::replace(&mut x.name, n.clone()), n);
			if out {
				x.meta.clone_from(&sc.open_meta);
			}
			// keep the names apart while the list grows
			b.list.push(Strip { ..x.clone() });
		}
		let first = b.list.len() - strips.len();
		let link = b.list[..first].iter().map(|s| s.link).max().unwrap_or(0);
		let mut l = Vec::new();
		for (k, x) in strips.iter().enumerate() {
			let q = &mut b.list[first + k];
			q.sources.iter_mut().chain([&mut q.meta]).for_each(|n| if let Some(m) = names.get(n) { n.clone_from(m) });
			q.sources.retain(|n| names.values().any(|m| m == n));
			if q.link != 0 {
				q.link += link;
			}
			if x.meta == sc.open_meta {
				l.push(first + k);
			}
		}
		l.retain(|i| inputs(&b.list[*i].kind).is_none_or(|n| b.list[*i].sources.len() == n));
		// everything moves, also what is inside metas
		for q in &mut b.list[first..] {
			q.start += by;
			if q.kind == "meta" {
				let o = Set(q).f("origin") + by;
				q.params.insert("origin".into(), o.into());
			}
		}
		b.room(&l, a.overlap.unwrap_or(Overlap::Channel));
		let l = find_all(&b, &strips.iter().map(|s| s.name.clone()).collect::<Vec<_>>()).into_iter().filter(|i| b.list[*i].meta == sc.open_meta).collect::<Vec<_>>();
		b.select(&l);
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		let id = s.doc.scene;
		for c in curves {
			let mut p = r3d_core::reflect::split(&c.path);
			if let Some(n) = names.get(&p[1]) {
				p[1].clone_from(n);
				let mut c = FCurve { path: r3d_core::rename::join(&p), ..c };
				crate::seq::edit::later(&mut c, by);
				r3d_2d::keys::put(&mut s.doc, id, &c.path, c.keys.to_vec());
			}
		}
		if let Some(n) = d.strips.first() {
			s.doc.active_scene_mut().active_strip.clone_from(n);
		}
		Ok(d)
	})
	.keys(&["sequencer:Ctrl+V"])
	.menu("Sequencer/Strip");
	r.add::<Gaps, _, _>("strip.close_gaps", "Close Gaps", "Move everything after a gap to the left until nothing is empty: the first gap from the current frame on, or all of them.", |s, a| {
		let f = a.frame.unwrap_or(now(s));
		let meta = s.doc.active_scene().open_meta.clone();
		let mut b = Board::new(&s.doc);
		let mut l = b.gaps(&meta, f, f64::INFINITY);
		// the gap the frame lies in begins before it
		if let Some(g) = l.first_mut().filter(|g| g.0 == f) {
			g.0 = b.list.iter().filter(|x| x.meta == meta && x.end() <= f).map(|x| x.end()).fold(f64::NEG_INFINITY, f64::max).max(if f < g.1 && a.frame.is_none() { s.doc.active_scene().frame_start as f64 } else { f64::NEG_INFINITY });
			if !g.0.is_finite() {
				g.0 = f;
			}
		}
		if !a.all {
			l.truncate(1);
		}
		if l.is_empty() {
			bail!("there is no gap after frame {f}");
		}
		let all: f64 = l.iter().map(|g| g.1 - g.0).sum();
		l.iter().rev().for_each(|g| b.ripple(&meta, g.1, g.0 - g.1, &[]));
		b.finish(&mut s.doc);
		Ok(json!({ "gaps": l.len(), "frames": all }))
	})
	.keys(&["sequencer:Backspace"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Insert, _, _>("strip.insert_gap", "Insert Gap", "Make room at a frame: everything after it moves to the right.", |s, a| {
		let f = a.frame.unwrap_or(now(s));
		let meta = s.doc.active_scene().open_meta.clone();
		let mut b = Board::new(&s.doc);
		if a.cut {
			let l: Vec<usize> = (0..b.list.len()).filter(|i| b.list[*i].meta == meta && !b.is_locked(&b.list[*i])).collect();
			b.split(&l, f, false);
		}
		b.ripple(&meta, f, whole(a.length.max(0.0)), &[]);
		b.finish(&mut s.doc);
		Ok(json!({ "frame": f, "frames": a.length }))
	})
	.keys(&["sequencer:Shift+Equals"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Snap, _, _>("strip.snap", "Snap Strips to Frame", "Put the beginning of the selected strips at the current frame.", |s, a| {
		let f = a.frame.unwrap_or(now(s));
		let (mut b, l) = a.which.open(s)?;
		let names: Vec<String> = l.iter().map(|i| b.list[*i].name.clone()).collect();
		let (from, to) = b.span(&l);
		for i in l.iter().filter(|i| b.list[**i].sources.is_empty()).copied().collect::<Vec<_>>() {
			let q = &b.list[i];
			let by = match (a.each, a.end) {
				(true, true) => f - q.end(),
				(true, false) => f - q.start,
				(false, true) => f - to,
				_ => f - from,
			};
			b.shift(i, by);
		}
		b.settle();
		b.room(&l, Overlap::Channel);
		let l = find_all(&b, &names);
		Ok(end(s, b, &l))
	})
	.keys(&["sequencer:Shift+S"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Swap, _, _>("strip.swap", "Swap Strips", "Change places with the next or the previous strip on the channel.", |s, a| {
		let i = a.which.one(s)?;
		let mut b = Board::new(&s.doc);
		let j = beside(&b, i, !a.left).ok_or_else(|| anyhow!("{} has no strip {} it on its channel", b.list[i].name, if a.left { "before" } else { "after" }))?;
		let (x, y) = if a.left { (j, i) } else { (i, j) };
		let gap = b.list[y].start - b.list[x].end();
		let at = b.list[x].start;
		let (p, q) = (at - b.list[y].start, at + b.list[y].length + gap - b.list[x].start);
		b.shift(y, p);
		b.shift(x, q);
		Ok(end(s, b, &[y, x]))
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Toggle, _, _>("strip.mute", "Mute Strips", "Hide strips and silence their sound, or show them again.", |s, a| {
		let mut b = Board::new(&s.doc);
		let l = a.which.find(s)?;
		let l: Vec<usize> = if a.others { (0..b.list.len()).filter(|i| !l.contains(i) && b.list[*i].meta == s.doc.active_scene().open_meta).collect() } else { l };
		let on = a.on.unwrap_or(a.others || !l.iter().all(|i| b.list[*i].mute));
		l.iter().for_each(|i| b.list[*i].mute = on);
		Ok(json!({ "strips": end(s, b, &l).strips, "on": on }))
	})
	.keys(&["sequencer:H"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Toggle, _, _>("strip.lock", "Lock Strips", "Protect strips from being moved, trimmed and deleted.", |s, a| {
		let mut b = Board::new(&s.doc);
		let l = a.which.find(s)?;
		let l: Vec<usize> = if a.others { (0..b.list.len()).filter(|i| !l.contains(i)).collect() } else { l };
		let on = a.on.unwrap_or(!l.iter().all(|i| b.list[*i].locked));
		l.iter().for_each(|i| b.list[*i].locked = on);
		Ok(json!({ "strips": end(s, b, &l).strips, "on": on }))
	})
	.keys(&["sequencer:Ctrl+H"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Channel, _, _>("strip.channel", "Channel Settings", "Name, mute, lock a channel or change the loudness of its sounds.", |s, a| {
		if a.channel < 1 || a.channel > 999 {
			bail!("give a channel from 1 on");
		}
		let l = &mut s.doc.active_scene_mut().channels;
		let i = a.channel as usize - 1;
		if l.len() <= i {
			l.resize(i + 1, Default::default());
		}
		let c = &mut l[i];
		c.name = a.name.unwrap_or(std::mem::take(&mut c.name));
		c.mute = a.mute.unwrap_or(c.mute);
		c.lock = a.lock.unwrap_or(c.lock);
		c.volume = a.volume.unwrap_or(c.volume).max(0.0);
		Ok(json!({ "channel": a.channel, "name": c.name, "mute": c.mute, "lock": c.lock, "volume": c.volume }))
	})
	.menu("Sequencer/Strip");
	r.add::<Named, _, _>("strip.rename", "Rename Strip", "Give a strip another name; effects, masks and keys find it again.", |s, a| {
		let sc = s.doc.active_scene();
		let old = if a.strip.is_empty() { sc.active_strip.clone() } else { a.strip };
		if !sc.strips.iter().any(|x| x.name == old) {
			bail!("there is no strip '{old}'");
		}
		if a.name.trim().is_empty() {
			bail!("give a name");
		}
		let p = format!("scenes/{}/strips/{}/name", r3d_core::reflect::seg(&sc.name), r3d_core::reflect::seg(&old));
		let id = s.doc.scene;
		let k = s.doc.active_scene().strips.iter().position(|x| x.name == old).unwrap();
		s.doc.set_value(&p, &Value::Str(a.name.trim().into()))?;
		Ok(json!({ "name": s.doc.get(id).unwrap().strips[k].name }))
	})
	.keys(&["sequencer:F2"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Which, _, _>("strip.meta_make", "Make Meta Strip", "Put strips into one that behaves like a single strip.", |s, a| {
		let (mut b, mut l) = a.open(s)?;
		// effects on them come along, or they would lose them
		for i in 0..b.list.len() {
			if !l.contains(&i) && !b.list[i].sources.is_empty() && b.list[i].sources.iter().all(|n| l.iter().any(|j| b.list[*j].name == *n)) {
				l.push(i);
			}
		}
		let (from, to) = b.span(&l);
		let q = &b.list[l[0]];
		let channel = l.iter().map(|i| b.list[*i].channel).min().unwrap_or(1);
		let mut m = Strip { name: "Meta".into(), kind: "meta".into(), meta: q.meta.clone(), start: from, length: to - from, source_length: to - from, channel, ..Default::default() };
		m.params.insert("origin".into(), from.into());
		m.name = b.name(&m.name);
		for i in &l {
			b.list[*i].meta.clone_from(&m.name);
			b.list[*i].selected = false;
		}
		m.channel = b.free(&m.meta, from, to, channel, &[]);
		b.list.push(m);
		let i = b.list.len() - 1;
		b.select(&[i]);
		let d = end(s, b, &[i]);
		s.doc.active_scene_mut().active_strip.clone_from(&d.strips[0]);
		Ok(json!({ "strip": d.strips[0], "inside": l.len() }))
	})
	.keys(&["sequencer:Ctrl+G"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Which, _, _>("strip.meta_break", "Break Up Meta Strip", "Take the strips out of metas again.", |s, a| {
		let (mut b, l) = a.open(s)?;
		let l: Vec<String> = l.into_iter().filter(|i| b.list[*i].kind == "meta").map(|i| b.list[i].name.clone()).collect();
		if l.is_empty() {
			bail!("select a meta strip");
		}
		let mut out: Vec<String> = Vec::new();
		for n in l {
			let i = b.find(&n).unwrap();
			let m = b.list[i].clone();
			let t = Timing::new(&m);
			let v = t.even().filter(|v| *v > 0.0).ok_or_else(|| anyhow!("{n} changes its speed; set it to a constant one first (strip.speed)"))?;
			let origin = Set(&m).f("origin");
			let kids: Vec<usize> = (0..b.list.len()).filter(|j| b.list[*j].meta == n).collect();
			let low = kids.iter().map(|j| b.list[*j].channel).min().unwrap_or(1);
			for j in &kids {
				let q = &b.list[*j];
				let start = m.start + (q.start - origin - m.offset) / v;
				b.shift(*j, start - q.start);
				let q = &mut b.list[*j];
				if v != 1.0 {
					q.length = (q.length / v).max(1.0);
					q.speed *= v;
					q.retime.iter_mut().for_each(|k| k.at /= v);
				}
				q.meta.clone_from(&m.meta);
				q.mute |= m.mute;
				q.channel += m.channel - low;
			}
			let names: Vec<String> = kids.iter().map(|j| b.list[*j].name.clone()).collect();
			b.list.remove(i);
			let k = find_all(&b, &names);
			b.room(&k, Overlap::Channel);
			out.extend(names);
		}
		let l = find_all(&b, &out);
		b.select(&l);
		let d = done(&b, &l);
		b.write(&mut s.doc);
		Ok(d)
	})
	.keys(&["sequencer:Ctrl+Alt+G"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Meta, _, _>("strip.meta_open", "Open Meta Strip", "Work on the strips inside a meta strip, or go back out of it.", |s, a| {
		let sc = s.doc.active_scene_mut();
		let is = |n: &str| sc.strips.iter().any(|x| x.name == n && x.kind == "meta" && x.name != sc.open_meta);
		let n = if a.strip.is_empty() { sc.active_strip.clone() } else { a.strip.clone() };
		if a.strip != "-" && is(&n) {
			sc.open_meta.clone_from(&n);
		} else if a.strip.is_empty() || a.strip == "-" {
			if sc.open_meta.is_empty() {
				bail!("select a meta strip to open it");
			}
			let out = std::mem::take(&mut sc.open_meta);
			sc.open_meta = sc.strips.iter().find(|x| x.name == out).map(|x| x.meta.clone()).unwrap_or_default();
			sc.active_strip = out;
		} else {
			bail!("'{n}' is not a meta strip");
		}
		Ok(json!({ "open": sc.open_meta }))
	})
	.keys(&["sequencer:Tab"])
	.menu("Sequencer/Strip")
	.poll(has_strips);
	r.add::<Toggle, _, _>("strip.link", "Link Strips", "Linked strips are selected, moved and cut together, like a film and its sound.", |s, a| {
		let mut b = Board::new(&s.doc);
		let l = a.which.find(s)?;
		let same = l.iter().all(|i| b.list[*i].link != 0 && b.list[*i].link == b.list[l[0]].link);
		let on = a.on.unwrap_or(!same);
		let n = if on { b.list.iter().map(|s| s.link).max().unwrap_or(0) + 1 } else { 0 };
		l.iter().for_each(|i| b.list[*i].link = n);
		Ok(json!({ "strips": end(s, b, &l).strips, "on": on }))
	})
	.menu("Sequencer/Strip")
	.poll(has_strips);
}
