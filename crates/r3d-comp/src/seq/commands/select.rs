//! Selecting strips and their edges.
use super::*;

#[derive(Clone, Copy, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum How {
	/// These and nothing else
	#[default]
	Set,
	Add,
	Remove,
	/// Those that are selected are not any more, and the other way round
	Toggle,
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Part {
	#[default]
	Whole,
	/// Only the left edge
	Left,
	Right,
	Both,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Pick {
	/// Names of strips, * and ? stand for anything
	strips: Vec<String>,
	how: How,
	/// Which part: the whole strip or an edge, for trimming
	part: Part,
	/// Strips linked to these as well: the sound of a film
	linked: bool,
}
impl Default for Pick {
	fn default() -> Self {
		Pick { strips: Vec::new(), how: How::Set, part: Part::Whole, linked: true }
	}
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
enum All {
	#[default]
	Select,
	/// All, or nothing when something is selected
	Toggle,
	Deselect,
	Invert,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AllOf {
	action: All,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Box_ {
	/// First and last frame
	from: f64,
	to: f64,
	/// Lowest and highest channel
	low: i32,
	high: i32,
	how: How,
	/// Edges that lie in it instead of whole strips
	edges: bool,
}
impl Default for Box_ {
	fn default() -> Self {
		Box_ { from: f64::MIN, to: f64::MAX, low: 1, high: 999, how: How::Set, edges: false }
	}
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
enum Like {
	/// Of the same kind
	#[default]
	Kind,
	/// On the same channels
	Channel,
	/// From the same file, scene or drawing
	Source,
	/// Effects on them and what they work on
	Effects,
	/// At the same time
	Overlap,
	/// Linked with them
	Linked,
	/// With the same colour in the timeline
	Tag,
	/// Next to them on their channel
	Neighbors,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Grouped {
	#[serde(flatten)]
	which: Which,
	by: Like,
	/// Keep what is selected
	extend: bool,
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
enum Side {
	/// Everything that begins after the frame
	#[default]
	Right,
	/// Everything that ends before it
	Left,
	/// Everything that shows at the frame
	At,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Sided {
	side: Side,
	/// Default: the current frame
	frame: Option<f64>,
	extend: bool,
}
/// `first` becomes the active strip, or else the first of those that are hit.
fn apply(s: &mut Session, hit: &[usize], first: Option<usize>, how: How, part: Part) -> Json {
	let sc = s.doc.active_scene_mut();
	let meta = sc.open_meta.clone();
	let mut active = None;
	for (i, x) in sc.strips.iter_mut().enumerate() {
		let on = hit.contains(&i);
		if x.meta != meta && !on {
			(x.selected, x.selected_left, x.selected_right) = (false, false, false);
			continue;
		}
		let (l, r) = (matches!(part, Part::Left | Part::Both), matches!(part, Part::Right | Part::Both));
		match how {
			How::Set => (x.selected, x.selected_left, x.selected_right) = (on, on && l, on && r),
			How::Add if on => (x.selected, x.selected_left, x.selected_right) = (true, l || x.selected && x.selected_left && part != Part::Whole, r || x.selected && x.selected_right && part != Part::Whole),
			How::Remove if on => (x.selected, x.selected_left, x.selected_right) = (false, false, false),
			How::Toggle if on => {
				let v = !(x.selected && x.selected_left == l && x.selected_right == r);
				(x.selected, x.selected_left, x.selected_right) = (v, v && l, v && r);
			}
			_ => {}
		}
		if on && x.selected && (active.is_none() || first == Some(i)) {
			active = Some(x.name.clone());
		}
	}
	if let Some(n) = active {
		sc.active_strip = n;
	}
	json!({ "selected": sc.strips.iter().filter(|x| x.selected).map(|x| &x.name).collect::<Vec<_>>() })
}

pub fn register(r: &mut Registry) {
	r.add::<Pick, _, _>("strip.select", "Select Strips", "Select strips by name, whole or by an edge. The first one becomes the active strip.", |s, a| {
		let name = a.strips.first().cloned().unwrap_or_default();
		let mut hit = if a.strips.is_empty() { Vec::new() } else { Which { strips: a.strips }.find(s)? };
		let first = hit.iter().copied().find(|i| wild(&name, &s.doc.active_scene().strips[*i].name));
		if a.linked {
			let l = &s.doc.active_scene().strips;
			let links: Vec<i32> = hit.iter().map(|i| l[*i].link).filter(|n| *n != 0).collect();
			let more: Vec<usize> = (0..l.len()).filter(|i| links.contains(&l[*i].link) && !hit.contains(i)).collect();
			hit.extend(more);
		}
		Ok(apply(s, &hit, first, a.how, a.part))
	})
	.menu("Sequencer/Select");
	r.add::<AllOf, _, _>("strip.select_all", "Select All Strips", "Select everything, nothing, or the others.", |s, a| {
		let sc = s.doc.active_scene();
		let l: Vec<(usize, bool)> = sc.strips.iter().enumerate().filter(|x| x.1.meta == sc.open_meta).map(|x| (x.0, x.1.selected)).collect();
		let any = l.iter().any(|x| x.1);
		let hit: Vec<usize> = l.iter().filter(|x| match a.action { All::Select => true, All::Deselect => false, All::Toggle => !any, All::Invert => !x.1 }).map(|x| x.0).collect();
		Ok(apply(s, &hit, None, How::Set, Part::Whole))
	})
	.keys(&["sequencer:A"])
	.menu("Sequencer/Select")
	.poll(has_strips);
	r.add::<Box_, _, _>("strip.select_box", "Box Select Strips", "Strips that touch a range of frames and channels.", |s, a| {
		let sc = s.doc.active_scene();
		let inside = |x: &Strip| x.meta == sc.open_meta && (a.low..=a.high).contains(&x.channel);
		if a.edges {
			let part = |x: &Strip| ((a.from..=a.to).contains(&x.start), (a.from..=a.to).contains(&x.end()));
			let l: Vec<(usize, (bool, bool))> = sc.strips.iter().enumerate().filter(|x| inside(x.1)).map(|x| (x.0, part(x.1))).filter(|x| x.1.0 || x.1.1).collect();
			let mut j = if a.how == How::Set { apply(s, &[], None, How::Set, Part::Whole) } else { Json::Null };
			for (p, q) in [((true, false), Part::Left), ((false, true), Part::Right), ((true, true), Part::Both)] {
				let h: Vec<usize> = l.iter().filter(|x| x.1 == p).map(|x| x.0).collect();
				j = apply(s, &h, None, if a.how == How::Set { How::Add } else { a.how }, q);
			}
			return Ok(j);
		}
		let hit: Vec<usize> = sc.strips.iter().enumerate().filter(|x| inside(x.1) && x.1.start <= a.to && x.1.end() >= a.from).map(|x| x.0).collect();
		Ok(apply(s, &hit, None, a.how, Part::Whole))
	})
	.menu("Sequencer/Select")
	.poll(has_strips);
	r.add::<Sided, _, _>("strip.select_side", "Select on One Side", "Everything after a frame, before it, or at it.", |s, a| {
		let f = a.frame.unwrap_or(now(s));
		let sc = s.doc.active_scene();
		let hit: Vec<usize> = sc
			.strips
			.iter()
			.enumerate()
			.filter(|x| x.1.meta == sc.open_meta && match a.side { Side::Right => x.1.start >= f - SAME, Side::Left => x.1.end() <= f + SAME, Side::At => x.1.start <= f && x.1.end() > f })
			.map(|x| x.0)
			.collect();
		Ok(apply(s, &hit, None, if a.extend { How::Add } else { How::Set }, Part::Whole))
	})
	.menu("Sequencer/Select")
	.poll(has_strips);
	r.add::<Grouped, _, _>("strip.select_grouped", "Select Similar Strips", "Strips that have something in common with the selected ones.", |s, a| {
		let v = a.which.find(s)?;
		let sc = s.doc.active_scene();
		let l = &sc.strips;
		let like = |x: &Strip, y: &Strip| match a.by {
			Like::Kind => x.kind == y.kind,
			Like::Channel => x.channel == y.channel,
			Like::Source => x.kind == y.kind && x.path == y.path && x.scene == y.scene && x.drawing == y.drawing,
			Like::Effects => x.sources.contains(&y.name) || y.sources.contains(&x.name),
			Like::Overlap => x.start < y.end() && y.start < x.end(),
			Like::Linked => x.link != 0 && x.link == y.link,
			Like::Tag => x.tag == y.tag,
			Like::Neighbors => x.channel == y.channel && ((x.end() - y.start).abs() < 0.5 || (y.end() - x.start).abs() < 0.5),
		};
		let hit: Vec<usize> = (0..l.len()).filter(|i| l[*i].meta == sc.open_meta && (v.contains(i) || v.iter().any(|j| like(&l[*i], &l[*j])))).collect();
		Ok(apply(s, &hit, None, if a.extend { How::Add } else { How::Set }, Part::Whole))
	})
	.keys(&["sequencer:Shift+G"])
	.menu("Sequencer/Select")
	.poll(has_strips);
}
