//! Editing coordinates: selecting, moving, joining and cutting them.
use super::chart::{Sides, Split, meet, next};
use super::{Work, each_uv as each, stats};
use crate::edit::in_edit_mode;
use crate::topo::NIL;
use anyhow::{Result, anyhow, bail};
use glam::Vec2;
use r3d_core::command::Drag;
use rayon::prelude::*;
use r3d_core::{AttrData, Domain, Mesh, NoParams, ReflectEnum, Registry, Session, attr};
use serde_json::{Value as Json, json};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum How {
	#[default]
	Set,
	Add,
	Remove,
	Toggle,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Axis {
	#[default]
	Auto,
	X,
	Y,
	Both,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum To {
	#[default]
	Average,
	Min,
	Max,
	Middle,
	Value,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Gap {
	/// as they are
	#[default]
	Keep,
	Even,
	/// by the length of the edges of the mesh
	Geometry,
}

/// What an area picks.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum By {
	#[default]
	Point,
	/// edges with both ends inside
	Edge,
	/// faces with their middle inside
	Face,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SnapTo {
	#[default]
	Pixels,
	/// their middle comes to the 2D cursor
	Cursor,
	/// the nearest point that is not selected
	Nearest,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CursorTo {
	#[default]
	Selected,
	Pixels,
	Origin,
}

params! {
	struct Transform {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Move by, in units of the square
		translate: [f32; 2],
		/// Turn by these degrees, counter-clockwise
		angle: f32,
		scale: [f32; 2] = [1.0, 1.0],
		/// Bring the middle of the selection to this place, instead of moving it by `translate`
		to: Option<[f32; 2]>,
		/// Middle of turning and scaling; default: the middle of the selection
		center: Option<[f32; 2]>,
		/// Every island about its own middle
		individual: bool,
		/// Snap the result to pixels of a texture of this size
		snap: Option<[f32; 2]>,
	}
	struct Pick {
		/// Corners of faces, by number
		corners: Vec<u32>,
		/// Whole faces
		faces: Vec<u32>,
		/// Vertices of the mesh, with all their coordinates
		verts: Vec<u32>,
		/// Everything inside this box: min u, min v, max u, max v
		r#box: Option<[f32; 4]>,
		/// Everything inside this outline
		polygon: Vec<[f32; 2]>,
		/// Everything inside this circle: u, v, radius
		circle: Option<[f32; 3]>,
		/// What box, polygon and circle pick: point, edge or face
		by: By,
		/// set, add, remove or toggle
		action: How,
		/// Also the coordinates of neighbours at the same place
		sticky: bool = true,
		/// All coordinates of the same vertices, wherever they lie
		shared: bool,
		/// Whole islands
		islands: bool,
	}
	struct Align {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// x: all get the same u; y: the same v; both; auto: the one they differ in least
		axis: Axis,
		/// average, min, max, middle or value
		to: To,
		/// For `value`
		value: f32,
		/// Line up whole islands instead of single points
		islands: bool,
	}
	struct Straighten {
		/// Spacing along the line: keep, even or geometry
		spacing: Gap,
	}
	struct Merge {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		threshold: f32 = 0.0001,
	}
	struct Stitch {
		/// Keep the size of the islands that are moved
		keep_size: bool = true,
		/// Move islands to where they fit; off = only pull the borders together
		snap_islands: bool = true,
		/// Only coordinates nearer than this, 0 = all
		limit: f32,
		/// Remove the seam marks between what was joined
		clear_seams: bool = true,
	}
	struct Rip {
		/// Move the ripped part by
		translate: [f32; 2],
	}
	struct Pin {
		/// Remove the pins
		clear: bool,
		/// Swap pinned and free ones
		invert: bool,
	}
	struct Seams {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Remove other seams inside of the islands
		clear: bool = true,
		/// Mark the borders sharp as well
		sharp: bool,
	}
	struct AutoSeams {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// Faces that meet at more than this many degrees are parted
		angle: f32 = 66.0,
		/// Cut closed pieces and handles, so that all can be laid flat
		open: bool = true,
		/// Remove the seams there are
		clear: bool,
	}
	struct Flip {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// x: left and right; y: up and down
		axis: Axis = Axis::X,
		/// Only islands that lie on their back
		only_flipped: bool,
	}
	struct Grow {
		steps: u32 = 1,
	}
	struct Loop {
		/// Corner whose edge to the next corner of its face is on the line
		corner: u32,
		/// The edges side by side with it instead of those that go on from it
		ring: bool,
		/// set, add, remove or toggle
		action: How,
	}
	struct Mark {
		/// Take the marks away
		clear: bool,
	}
	struct SnapSelected {
		/// pixels, cursor or nearest
		to: SnapTo,
		/// Size of the texture in pixels
		size: [f32; 2] = [1024.0, 1024.0],
	}
	struct SnapCursor {
		/// selected (its middle), pixels or origin
		to: CursorTo,
		/// Size of the texture in pixels
		size: [f32; 2] = [1024.0, 1024.0],
	}
}

fn middle(l: impl Iterator<Item = Vec2>) -> Vec2 {
	let (a, b) = l.fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
	if a.x > b.x { Vec2::ZERO } else { (a + b) * 0.5 }
}
fn picked(w: &Work) -> Result<Vec<usize>> {
	let l: Vec<usize> = (0..w.sel.len()).filter(|&c| w.sel[c]).collect();
	if l.is_empty() { Err(anyhow!("no coordinates are selected")) } else { Ok(l) }
}
fn transform(w: &mut Work, a: &Transform) -> Result<Json> {
	let l = picked(w)?;
	let (r, s) = (Vec2::from_angle(a.angle.to_radians()), Vec2::from(a.scale));
	let t = a.to.map_or(Vec2::from(a.translate), |to| Vec2::from(to) - middle(l.iter().map(|&c| w.uv[c])));
	let snap = |p: Vec2| a.snap.map_or(p, |s| { let s = Vec2::from(s).max(Vec2::ONE); (p * s).round() / s });
	let mut groups = vec![l];
	if a.individual {
		let i = w.islands();
		groups = (0..i.faces.len()).map(|k| w.corners(&i, k).filter(|&c| w.sel[c]).collect::<Vec<_>>()).filter(|l| !l.is_empty()).collect();
	}
	let mut n = 0;
	for l in groups {
		let c = a.center.map_or_else(|| middle(l.iter().map(|&c| w.uv[c])), Vec2::from);
		l.iter().for_each(|&i| w.uv[i] = snap(c + t + r.rotate((w.uv[i] - c) * s)));
		n += l.len();
	}
	w.changed = true;
	Ok(json!({ "corners": n }))
}
fn select(w: &mut Work, a: &Pick) -> Result<Json> {
	let n = w.m.corners();
	let mut hit = vec![false; n];
	for &c in &a.corners {
		*hit.get_mut(c as usize).ok_or_else(|| anyhow!("there is no corner {c}"))? = true;
	}
	for &f in &a.faces {
		if f as usize >= w.m.faces() {
			bail!("there is no face {f}");
		}
		hit[w.m.face_range(f as usize)].fill(true);
	}
	if !a.verts.is_empty() {
		w.m.corner_verts.iter().zip(&mut hit).filter(|x| a.verts.contains(x.0)).for_each(|x| *x.1 = true);
	}
	let boxed = |p: Vec2| a.r#box.is_some_and(|b| p.x >= b[0] && p.y >= b[1] && p.x <= b[2] && p.y <= b[3]);
	let round = |p: Vec2| a.circle.is_some_and(|c| p.distance_squared(Vec2::new(c[0], c[1])) <= c[2] * c[2]);
	let line = &a.polygon;
	let bounds = line.iter().fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(Vec2::from(*p)), b.max(Vec2::from(*p))));
	let fenced = |p: Vec2| line.len() > 2 && p.cmpge(bounds.0).all() && p.cmple(bounds.1).all() && (0..line.len()).filter(|&i| { let (q, r) = (line[i], line[(i + 1) % line.len()]); (q[1] > p.y) != (r[1] > p.y) && p.x < q[0] + (p.y - q[1]) / (r[1] - q[1]) * (r[0] - q[0]) }).count() % 2 == 1;
	let inside = |p: Vec2| boxed(p) || round(p) || fenced(p);
	if a.r#box.is_some() || a.circle.is_some() || !line.is_empty() {
		let hits: Vec<u32> = (0..w.m.faces())
			.into_par_iter()
			.filter(|&f| w.on[f])
			.flat_map_iter(|f| {
				let r = w.m.face_range(f);
				let n = r.len();
				let all = a.by == By::Face && inside(w.uv[r.clone()].iter().sum::<Vec2>() / n as f32);
				let s = r.start;
				let on: Vec<bool> = r.map(|c| all || a.by != By::Face && inside(w.uv[c])).collect();
				let by = a.by;
				(0..n).filter(move |&i| on[i] && (by != By::Edge || on[(i + 1) % n] || on[(i + n - 1) % n])).map(move |i| (s + i) as u32)
			})
			.collect();
		hits.iter().for_each(|&c| hit[c as usize] = true);
	}
	(0..n).for_each(|c| hit[c] &= w.on[w.cf[c] as usize]);
	if a.shared {
		let mut v = vec![false; w.m.verts()];
		(0..n).filter(|&c| hit[c]).for_each(|c| v[w.m.corner_verts[c] as usize] = true);
		(0..n).for_each(|c| hit[c] = v[w.m.corner_verts[c] as usize] && w.on[w.cf[c] as usize]);
	} else if a.sticky {
		spread(w, &mut hit);
	}
	if a.islands {
		let s = w.islands();
		for k in 0..s.faces.len() {
			if w.corners(&s, k).any(|c| hit[c]) {
				w.corners(&s, k).collect::<Vec<_>>().into_iter().for_each(|c| hit[c] = true);
			}
		}
	}
	take(w, &hit, a.action);
	done(w)
}
/// The line of edges that runs on through quads from the edge that starts at a corner, or the edges side by side with it.
fn select_loop(w: &mut Work, a: &Loop) -> Result<Json> {
	let n = w.m.corners();
	let start = a.corner as usize;
	if start >= n || !w.on[w.cf[start] as usize] {
		bail!("there is no corner {} to work on", a.corner);
	}
	let mut hit = vec![false; n];
	let step = |c: usize| next(&w.m, w.cf[c], c);
	// the same edge seen from the face on its other side, if the map hangs together there
	let over = |c: usize| w.sides.pair(&w.m, w.m.corner_edges[c] as usize).filter(|&[x, y]| meet(&w.m, &w.cf, &w.uv, x, y)).map(|[x, y]| if x == c { y } else { x });
	let quad = |c: usize| w.m.face_range(w.cf[c] as usize).len() == 4;
	let mut mark = |c: usize| { let new = !hit[c]; hit[c] = true; hit[step(c)] = true; new };
	let mut edges = 1;
	mark(start);
	if a.ring {
		for first in [Some(start), over(start)].into_iter().flatten() {
			let mut c = first;
			while quad(c) {
				c = step(step(c));
				if !mark(c) {
					break;
				}
				edges += 1;
				match over(c) {
					Some(o) => { mark(o); c = o }
					None => break,
				}
			}
		}
	} else if over(start).is_none() {
		// along the border
		let mut c = start;
		loop {
			c = step(c);
			let mut guard = 0;
			while let Some(o) = over(c).filter(|_| guard < 1000) {
				(c, guard) = (step(o), guard + 1);
			}
			if c == start || guard >= 1000 {
				break;
			}
			mark(c);
			edges += 1;
			if edges > n {
				break;
			}
		}
	} else {
		// straight on where four faces meet: from the end of the edge, and from its start
		'ways: for forward in [true, false] {
			let mut c = if forward { start } else { over(start).unwrap() };
			for _ in 0..n {
				// round the vertex at the end of the edge: next edge of this face, over it, next again
				let side = step(c);
				let Some(o) = over(side) else { break };
				let on = step(o);
				// four faces meet when two more steps lead back to the edge
				let Some(back1) = over(on) else { break };
				let Some(back2) = over(step(back1)) else { break };
				if step(back2) != over(c).unwrap_or(usize::MAX) {
					break;
				}
				if on == start {
					break 'ways;
				}
				if Some(on) == over(start) {
					break;
				}
				mark(on);
				mark(back1);
				edges += 1;
				c = on;
			}
		}
	}
	spread(w, &mut hit);
	take(w, &hit, a.action);
	let mut j = done(w)?;
	j["edges"] = json!(edges);
	Ok(j)
}
fn take(w: &mut Work, hit: &[bool], how: How) {
	for c in 0..hit.len() {
		w.sel[c] = match how {
			How::Set => hit[c],
			How::Add => w.sel[c] || hit[c],
			How::Remove => w.sel[c] && !hit[c],
			How::Toggle => w.sel[c] != hit[c],
		};
	}
}
fn spread(w: &Work, hit: &mut [bool]) {
	let t = w.twins();
	let mut on = vec![false; hit.len()];
	hit.iter().zip(&t).filter(|x| *x.0).for_each(|(_, t)| on[*t as usize] = true);
	hit.iter_mut().enumerate().for_each(|(c, h)| *h = on[t[c] as usize] && w.on[w.cf[c] as usize]);
}
fn done(w: &mut Work) -> Result<Json> {
	w.picked = true;
	Ok(json!({ "selected": w.sel.iter().filter(|s| **s).count() }))
}

/// Points of the map: corners at the same vertex and place are one.
struct Net {
	/// point of every corner
	id: Vec<u32>,
	/// corners of every selected point
	at: std::collections::BTreeMap<u32, Vec<u32>>,
}
impl Net {
	fn new(w: &Work) -> Net {
		let id = w.twins();
		let mut at: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
		(0..id.len()).filter(|&c| w.sel[c]).for_each(|c| at.entry(id[c]).or_default().push(c as u32));
		Net { id, at }
	}
	fn put(&self, w: &mut Work, p: u32, uv: Vec2) {
		self.at[&p].iter().for_each(|&c| w.uv[c as usize] = uv);
	}
}

fn align(w: &mut Work, a: &Align) -> Result<Json> {
	let l = picked(w)?;
	let goal = |v: &[f32]| {
		let (lo, hi) = v.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
		match a.to {
			To::Average => v.iter().sum::<f32>() / v.len() as f32,
			To::Min => lo,
			To::Max => hi,
			To::Middle => (lo + hi) * 0.5,
			To::Value => a.value,
		}
	};
	let size = { let (lo, hi) = l.iter().map(|&c| w.uv[c]).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p))); hi - lo };
	let ax: &[usize] = match a.axis {
		Axis::X => &[0],
		Axis::Y => &[1],
		Axis::Both => &[0, 1],
		Axis::Auto => if size.x <= size.y { &[0] } else { &[1] },
	};
	if a.islands {
		let s = w.islands();
		let k = w.chosen(&s)?;
		let bx: Vec<(Vec2, Vec2)> = k.iter().map(|&k| w.corners(&s, k).map(|c| w.uv[c]).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)))).collect();
		for &x in ax {
			let part = |b: &(Vec2, Vec2)| match a.to { To::Min => b.0[x], To::Max => b.1[x], _ => (b.0[x] + b.1[x]) * 0.5 };
			let v: Vec<f32> = bx.iter().map(part).collect();
			let g = goal(&v);
			for (i, &k) in k.iter().enumerate() {
				let mut d = Vec2::ZERO;
				d[x] = g - v[i];
				w.move_island(&s, k, |p| p + d);
			}
		}
		return Ok(json!({ "islands": k.len() }));
	}
	// one voice for every point, however many corners it has
	let net = Net::new(w);
	for &x in ax {
		let v: Vec<f32> = net.at.values().map(|c| w.uv[c[0] as usize][x]).collect();
		let g = goal(&v);
		l.iter().for_each(|&c| w.uv[c][x] = g);
	}
	w.changed = true;
	Ok(json!({ "points": net.at.len() }))
}
/// Lines of selected points along the borders and edges of the map.
fn lines(w: &Work, net: &Net) -> Vec<Vec<u32>> {
	let mut near: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
	for c in 0..w.m.corners() {
		if !w.sel[c] {
			continue;
		}
		let d = next(&w.m, w.cf[c], c);
		if w.sel[d] {
			let (a, b) = (net.id[c], net.id[d]);
			for (a, b) in [(a, b), (b, a)] {
				let l = near.entry(a).or_default();
				if !l.contains(&b) {
					l.push(b);
				}
			}
		}
	}
	let mut seen = std::collections::BTreeSet::new();
	let mut out = Vec::new();
	let walk = |s: u32, seen: &mut std::collections::BTreeSet<u32>| {
		let mut l = vec![s];
		seen.insert(s);
		while let Some(&n) = near[l.last().unwrap()].iter().find(|n| !seen.contains(n)) {
			seen.insert(n);
			l.push(n);
		}
		l
	};
	for (&s, l) in &near {
		if l.len() == 1 && !seen.contains(&s) {
			out.push(walk(s, &mut seen));
		}
	}
	for &s in near.keys() {
		if !seen.contains(&s) {
			out.push(walk(s, &mut seen));
		}
	}
	out
}
fn straighten(w: &mut Work, a: &Straighten) -> Result<Json> {
	picked(w)?;
	let net = Net::new(w);
	let l: Vec<Vec<u32>> = lines(w, &net).into_iter().filter(|l| l.len() > 2).collect();
	if l.is_empty() {
		bail!("select a line of at least three points");
	}
	for line in &l {
		let uv = |p: u32| w.uv[net.at[&p][0] as usize];
		let pos = |p: u32| w.m.positions[w.m.corner_verts[p as usize] as usize];
		let (s, e) = (uv(line[0]), uv(*line.last().unwrap()));
		let mut t = vec![0.0f32];
		for q in line.windows(2) {
			let d = match a.spacing {
				Gap::Keep => uv(q[0]).distance(uv(q[1])),
				Gap::Even => 1.0,
				Gap::Geometry => pos(q[0]).distance(pos(q[1])),
			};
			t.push(t.last().unwrap() + d.max(1e-9));
		}
		let all = *t.last().unwrap();
		let new: Vec<Vec2> = t.iter().map(|t| s.lerp(e, t / all)).collect();
		line.iter().zip(new).for_each(|(&p, q)| net.put(w, p, q));
	}
	w.changed = true;
	Ok(json!({ "lines": l.len() }))
}

/// Borders between selected coordinates that belong to the same edge of the mesh are brought together.
fn stitch(w: &mut Work, a: &Stitch) -> Result<Json> {
	// everything in reach, also faces that are not taken part
	let all = Sides::new(&w.m, &|_| true);
	let s = Split::by_uv(&w.m, &w.cf, &all, &|_| true, &w.uv);
	let any = |c: usize| w.sel[c];
	let mut list: Vec<([usize; 4], usize, usize)> = Vec::new();
	let mut edges = Vec::new();
	for e in 0..w.m.edges.len() {
		let Some([x, y]) = all.pair(&w.m, e) else { continue };
		let (x2, y2) = (next(&w.m, w.cf[x], x), next(&w.m, w.cf[y], y));
		// an edge counts when one side of it is selected
		if !(any(x) && any(x2) || any(y) && any(y2)) || meet(&w.m, &w.cf, &w.uv, x, y) {
			continue;
		}
		if a.limit > 0.0 && w.uv[x].distance(w.uv[y2]).max(w.uv[x2].distance(w.uv[y])) > a.limit {
			continue;
		}
		list.push(([x, x2, y2, y], s.piece[w.cf[x] as usize] as usize, s.piece[w.cf[y] as usize] as usize));
		edges.push(e);
	}
	if list.is_empty() {
		bail!("the selected edges are joined already, or nothing borders on them");
	}
	let mut moved = 0;
	if a.snap_islands {
		// the island with most faces stays, the others come to it one after the other
		let n = s.faces.len();
		let mut fixed = vec![false; n];
		loop {
			let edge = list.iter().find(|l| fixed[l.1] != fixed[l.2]);
			let Some(first) = edge else {
				// the next group begins with its largest island
				let Some(k) = list.iter().flat_map(|l| [l.1, l.2]).filter(|k| !fixed[*k]).max_by_key(|&k| (s.faces[k].len(), std::cmp::Reverse(k))) else { break };
				fixed[k] = true;
				continue;
			};
			let k = if fixed[first.1] { first.2 } else { first.1 };
			// all edges between this island and those that stand already
			let mut pairs = Vec::new();
			for (c, p, q) in &list {
				if *p == k && fixed[*q] {
					pairs.extend([(w.uv[c[0]], w.uv[c[2]]), (w.uv[c[1]], w.uv[c[3]])]);
				} else if *q == k && fixed[*p] {
					pairs.extend([(w.uv[c[2]], w.uv[c[0]]), (w.uv[c[3]], w.uv[c[1]])]);
				}
			}
			let n = pairs.len() as f32;
			let (ca, cb) = (pairs.iter().map(|p| p.0).sum::<Vec2>() / n, pairs.iter().map(|p| p.1).sum::<Vec2>() / n);
			let z = pairs.iter().fold(Vec2::ZERO, |s, (p, q)| { let (p, q) = (*p - ca, *q - cb); s + Vec2::new(p.dot(q), p.perp_dot(q)) });
			let d: f32 = pairs.iter().map(|p| (p.0 - ca).length_squared()).sum();
			let r = if z.length() < 1e-20 || d <= 0.0 { Vec2::X } else if a.keep_size { z.normalize() } else { z / d };
			w.move_island(&s, k, |p| cb + r.rotate(p - ca));
			fixed[k] = true;
			moved += 1;
		}
	}
	// what is still between them is shared out, at the whole point of either side
	let mut root: Vec<u32> = (0..w.m.corners() as u32).collect();
	let before = w.twins();
	let pairs: Vec<(u32, u32)> = list.iter().flat_map(|(c, ..)| [(before[c[0]], before[c[2]]), (before[c[1]], before[c[3]])]).collect();
	for (i, r) in crate::mods::unite(root.len(), pairs.iter().copied()).into_iter().enumerate() {
		root[i] = r;
	}
	let mut sum = vec![(Vec2::ZERO, 0u32); root.len()];
	let mut part = vec![false; root.len()];
	pairs.iter().for_each(|p| (part[p.0 as usize], part[p.1 as usize]) = (true, true));
	(0..root.len()).filter(|&i| part[i]).for_each(|i| {
		sum[root[i] as usize].0 += w.uv[i];
		sum[root[i] as usize].1 += 1;
	});
	for c in 0..root.len() {
		let b = before[c] as usize;
		if part[b] {
			let x = sum[root[b] as usize];
			w.uv[c] = x.0 / x.1 as f32;
		}
	}
	w.changed = true;
	Ok(json!({ "edges": edges, "islands_moved": moved }))
}
/// Faces whose corners are all selected come off; what is only touched by them stays.
fn rip(w: &mut Work, a: &Rip) -> Result<Json> {
	let l: Vec<usize> = (0..w.m.faces()).filter(|&f| w.on[f] && w.m.face_range(f).all(|c| w.sel[c])).collect();
	if l.is_empty() {
		bail!("select the coordinates of whole faces");
	}
	let mut on = vec![false; w.m.corners()];
	l.iter().for_each(|&f| on[w.m.face_range(f)].fill(true));
	// coordinates at the same place count as joined, so there has to be a gap
	let d = Vec2::from(a.translate);
	let d = if d == Vec2::ZERO { Vec2::splat(1e-4) } else { d };
	(0..on.len()).filter(|&c| on[c]).for_each(|c| w.uv[c] += d);
	w.sel = on;
	w.changed = true;
	w.picked = true;
	Ok(json!({ "faces": l.len() }))
}
fn weld(w: &mut Work, reach: f32) -> Result<usize> {
	let l = picked(w)?;
	let p: Vec<glam::Vec3> = l.iter().map(|&c| w.uv[c].extend(0.0)).collect();
	let map = crate::flat::near_map(&p, reach.max(0.0), None);
	let mut sum = vec![(Vec2::ZERO, 0u32); l.len()];
	map.iter().enumerate().for_each(|(i, &t)| {
		sum[t as usize].0 += w.uv[l[i]];
		sum[t as usize].1 += 1;
	});
	let mut n = 0;
	for (i, &t) in map.iter().enumerate() {
		let q = sum[t as usize].0 / sum[t as usize].1 as f32;
		n += (q != w.uv[l[i]]) as usize;
		w.uv[l[i]] = q;
	}
	w.changed = true;
	Ok(n)
}

fn mark_edges(s: &mut Session, o: r3d_core::Id<r3d_core::Object>, name: &str, on: &[bool], clear: &[bool]) {
	let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap();
	let m = s.doc.meshes.get_mut(id).unwrap();
	let mut v = m.bools(name).map_or_else(|| vec![0; m.edges.len()], |b| b.to_vec());
	for e in 0..v.len() {
		v[e] = (on[e] || v[e] != 0 && !clear[e]) as u8;
	}
	m.set_attr(name, Domain::Edge, AttrData::Bool(v.into()));
}
fn seams(s: &mut Session, a: Seams) -> Result<Json> {
	let l = super::gather(s, &a.objects)?;
	let mut n = 0;
	for w in l {
		let mut on = vec![false; w.m.edges.len()];
		let mut inner = vec![false; w.m.edges.len()];
		for e in 0..on.len() {
			match w.sides.pair(&w.m, e) {
				Some([x, y]) if meet(&w.m, &w.cf, &w.uv, x, y) => inner[e] = a.clear,
				Some(_) => {
					on[e] = true;
					n += 1;
				}
				None => {}
			}
		}
		mark_edges(s, w.object, attr::SEAM, &on, &inner);
		if a.sharp {
			mark_edges(s, w.object, attr::SHARP_EDGE, &on, &vec![false; on.len()]);
		}
	}
	Ok(json!({ "seams": n }))
}
fn auto_seams(s: &mut Session, a: AutoSeams) -> Result<Json> {
	let l = super::gather(s, &a.objects)?;
	let mut n = 0;
	for w in l {
		let old = w.m.bools(attr::SEAM);
		let cos = a.angle.to_radians().cos();
		let mut on: Vec<bool> = (0..w.m.edges.len())
			.map(|e| {
				let p = w.sides.pair(&w.m, e);
				p.is_some_and(|[x, y]| w.m.face_normal(w.cf[x] as usize).dot(w.m.face_normal(w.cf[y] as usize)) < cos) || !a.clear && old.is_some_and(|o| o[e] != 0)
			})
			.collect();
		if a.open {
			let i = Split::new(&w.m, &w.cf, &w.sides, &|f| w.on[f], &|e, _| !on[e]);
			let mut more = Vec::new();
			for k in 0..i.faces.len() {
				let h = super::cut::shape(&w.m, &i, k);
				if h.needs_cut() {
					more.extend(super::cut::cut(&w.m, &i, k));
				}
			}
			more.into_iter().for_each(|e| on[e as usize] = true);
		}
		// edges between faces that are not taken part keep their marks
		let mine: Vec<bool> = (0..on.len()).map(|e| w.sides.0[e][0] != NIL).collect();
		n += on.iter().filter(|x| **x).count();
		mark_edges(s, w.object, attr::SEAM, &on, &mine);
	}
	Ok(json!({ "seams": n }))
}

const CURSOR: &str = "uv_cursor";
/// The 2D cursor of the scene.
pub fn cursor(s: &Session) -> Vec2 {
	match s.doc.active_scene().tools.extra.get(CURSOR) {
		Some(r3d_core::Value::Vec2(v)) => *v,
		_ => Vec2::splat(0.5),
	}
}
fn snap_selected(w: &mut Work, a: &SnapSelected, cursor: Vec2) -> Result<Json> {
	let l = picked(w)?;
	let size = Vec2::from(a.size).max(Vec2::ONE);
	match a.to {
		SnapTo::Pixels => l.iter().for_each(|&c| w.uv[c] = (w.uv[c] * size).round() / size),
		SnapTo::Cursor => {
			let d = cursor - middle(l.iter().map(|&c| w.uv[c]));
			l.iter().for_each(|&c| w.uv[c] += d);
		}
		SnapTo::Nearest => {
			let rest: Vec<Vec2> = (0..w.sel.len()).filter(|&c| !w.sel[c] && w.on[w.cf[c] as usize]).map(|c| w.uv[c]).collect();
			if rest.is_empty() {
				bail!("everything is selected: nothing is left to snap to");
			}
			let net = Net::new(w);
			let to: Vec<(u32, Vec2)> = net.at.par_iter().map(|(p, c)| { let q = w.uv[c[0] as usize]; (*p, *rest.iter().min_by(|a, b| a.distance_squared(q).total_cmp(&b.distance_squared(q))).unwrap()) }).collect();
			to.into_iter().for_each(|(p, q)| net.put(w, p, q));
		}
	}
	w.changed = true;
	Ok(json!({ "corners": l.len() }))
}
/// Edges of the mesh with a side whose two ends are selected in the map.
fn mark_selected(s: &mut Session, a: Mark) -> Result<Json> {
	let l = super::gather_uv(s, &[])?;
	let mut n = 0;
	for w in l {
		picked(&w)?;
		let mut on = vec![false; w.m.edges.len()];
		(0..w.sel.len()).filter(|&c| w.sel[c] && w.sel[next(&w.m, w.cf[c], c)]).for_each(|c| on[w.m.corner_edges[c] as usize] = true);
		n += on.iter().filter(|x| **x).count();
		let none = vec![false; on.len()];
		if a.clear { mark_edges(s, w.object, attr::SEAM, &none, &on) } else { mark_edges(s, w.object, attr::SEAM, &on, &none) }
	}
	Ok(json!({ "edges": n }))
}

pub fn register(r: &mut Registry) {
	r.add::<SnapSelected, _, _>("uv.snap_selected", "Snap Selected UVs", "Bring the selected coordinates to pixels, to the 2D cursor or to their neighbours.", |s, a| {
		let c = cursor(s);
		each(s, &[], |w| snap_selected(w, &a, c))
	})
	.poll(in_edit_mode)
	.menu("UV");
	r.add::<SnapCursor, _, _>("uv.snap_cursor", "Snap 2D Cursor", "Bring the 2D cursor to the middle of the selected coordinates, to a pixel or to the corner of the square.", |s, a| {
		let size = Vec2::from(a.size).max(Vec2::ONE);
		let c = match a.to {
			CursorTo::Origin => Vec2::ZERO,
			CursorTo::Pixels => (cursor(s) * size).round() / size,
			CursorTo::Selected => {
				let l = super::gather_uv(s, &[])?;
				middle(l.iter().flat_map(|w| (0..w.sel.len()).filter(|&c| w.sel[c]).map(|c| w.uv[c])))
			}
		};
		s.doc.active_scene_mut().tools.extra.insert(CURSOR.into(), r3d_core::Value::Vec2(c));
		Ok(json!({ "cursor": c.to_array() }))
	})
	.menu("UV");
	r.add::<Mark, _, _>("uv.mark_seam", "Mark Seams in the Map", "Mark the edges that are selected in the map as seams.", mark_selected).poll(in_edit_mode).menu("UV");
	macro_rules! cmd {
		($p:ty, $id:expr, $label:expr, $doc:expr, $f:expr) => {
			r.add::<$p, _, _>($id, $label, $doc, |s, a| {
				#[allow(clippy::redundant_closure_call)]
				each(s, &[], |w| ($f)(w, &a))
			})
			.poll(in_edit_mode)
		};
	}
	r.add::<Transform, _, _>("uv.transform", "Transform UVs", "Move, turn and scale the selected coordinates.", |s, a| each(s, &a.objects.clone(), |w| transform(w, &a))).menu("UV");
	cmd!(Pick, "uv.select", "Select UVs", "Select coordinates by corner, face, vertex or box.", select).menu("Select/UV");
	cmd!(Loop, "uv.select_loop", "UV Loop", "Select the line of edges, or the ring, that an edge of the map belongs to.", select_loop).menu("Select/UV");
	cmd!(NoParams, "uv.select_all", "All UVs", "Select all coordinates of the selected faces.", |w: &mut Work, _: &NoParams| {
		(0..w.sel.len()).for_each(|c| w.sel[c] = w.on[w.cf[c] as usize]);
		done(w)
	})
	.keys(&["uv:A"])
	.menu("Select/UV");
	cmd!(NoParams, "uv.select_none", "No UVs", "Select no coordinates.", |w: &mut Work, _: &NoParams| {
		w.sel.fill(false);
		done(w)
	})
	.keys(&["uv:Alt+A"])
	.menu("Select/UV");
	cmd!(NoParams, "uv.select_invert", "Invert UVs", "Select what is not selected.", |w: &mut Work, _: &NoParams| {
		(0..w.sel.len()).for_each(|c| w.sel[c] = !w.sel[c] && w.on[w.cf[c] as usize]);
		done(w)
	})
	.keys(&["uv:Ctrl+I"])
	.menu("Select/UV");
	cmd!(NoParams, "uv.select_linked", "Linked UVs", "Grow the selection to whole islands.", |w: &mut Work, _: &NoParams| {
		let s = w.islands();
		for k in w.chosen(&s)? {
			w.corners(&s, k).collect::<Vec<_>>().into_iter().for_each(|c| w.sel[c] = true);
		}
		done(w)
	})
	.keys(&["uv:Ctrl+L"])
	.menu("Select/UV");
	cmd!(Grow, "uv.select_more", "More UVs", "Grow the selection by one ring of faces.", |w: &mut Work, a: &Grow| {
		for _ in 0..a.steps.min(1000) {
			let mut hit = w.sel.clone();
			for f in 0..w.m.faces() {
				let r = w.m.face_range(f);
				if w.on[f] && r.clone().any(|c| w.sel[c]) {
					hit[r].fill(true);
				}
			}
			spread(w, &mut hit);
			w.sel = hit;
		}
		done(w)
	})
	.keys(&["uv:Ctrl+NumpadAdd"])
	.menu("Select/UV");
	cmd!(Grow, "uv.select_less", "Fewer UVs", "Shrink the selection by one ring of faces.", |w: &mut Work, a: &Grow| {
		for _ in 0..a.steps.min(1000) {
			let mut out: Vec<bool> = w.sel.iter().map(|s| !s).collect();
			for f in 0..w.m.faces() {
				let r = w.m.face_range(f);
				if w.on[f] && r.clone().any(|c| !w.sel[c]) {
					out[r].fill(true);
				}
			}
			spread(w, &mut out);
			(0..out.len()).for_each(|c| w.sel[c] = w.sel[c] && !out[c]);
		}
		done(w)
	})
	.keys(&["uv:Ctrl+NumpadSubtract"])
	.menu("Select/UV");
	cmd!(NoParams, "uv.select_overlap", "Overlapping UVs", "Select faces that lie over others in the map.", |w: &mut Work, _: &NoParams| {
		let s = w.islands();
		let mut t = Vec::new();
		let mut own = Vec::new();
		for f in (0..w.m.faces()).filter(|&f| w.on[f]) {
			let one = Split { faces: vec![vec![f as u32]], piece: Vec::new(), local: Vec::new(), verts: Vec::new(), open: Vec::new() };
			let l = w.tris(&one, 0);
			own.extend(l.iter().map(|_| f as u32));
			t.extend(l);
		}
		w.sel.fill(false);
		for (a, b) in stats::clashes(&t) {
			let (a, b) = (own[a as usize], own[b as usize]);
			if a != b {
				[a, b].iter().for_each(|&f| w.sel[w.m.face_range(f as usize)].fill(true));
			}
		}
		let _ = s;
		done(w)
	})
	.menu("Select/UV");
	cmd!(NoParams, "uv.select_pinned", "Pinned UVs", "Select pinned coordinates.", |w: &mut Work, _: &NoParams| {
		(0..w.sel.len()).for_each(|c| w.sel[c] = w.pin[c] && w.on[w.cf[c] as usize]);
		done(w)
	})
	.menu("Select/UV");
	r.add::<Pin, _, _>("uv.pin", "Pin", "Hold the selected coordinates: unwrapping and relaxing leave them where they are.", |s, a| {
		let mut l = super::gather_uv(s, &[])?;
		let w = l.pop().unwrap();
		let c = picked(&w)?;
		let mut p = w.pin.clone();
		c.iter().for_each(|&c| p[c] = if a.invert { !p[c] } else { !a.clear });
		let id = s.doc.objects.get(w.object).unwrap().data_id::<Mesh>().unwrap();
		let m = s.doc.meshes.get_mut(id).unwrap();
		let n = p.iter().filter(|p| **p).count();
		if n == 0 { m.attrs.remove(attr::PIN_UV); } else { m.set_attr(attr::PIN_UV, Domain::Corner, AttrData::Bool(p.iter().map(|x| *x as u8).collect())) }
		Ok(json!({ "pinned": n }))
	})
	.poll(in_edit_mode)
	.keys(&["uv:P"])
	.menu("UV");
	r.add::<Align, _, _>("uv.align", "Align UVs", "Bring the selected coordinates, or whole islands, into line.", |s, a| each(s, &a.objects.clone(), |w| align(w, &a))).menu("UV");
	cmd!(Straighten, "uv.straighten", "Straighten UVs", "Lay lines of selected points straight from their first to their last point.", straighten).menu("UV");
	cmd!(NoParams, "uv.weld", "Weld UVs", "Put all selected coordinates at one place.", |w: &mut Work, _: &NoParams| {
		let l = picked(w)?;
		let net = Net::new(w);
		let mid = net.at.values().map(|c| w.uv[c[0] as usize]).sum::<Vec2>() / net.at.len() as f32;
		l.iter().for_each(|&c| w.uv[c] = mid);
		w.changed = true;
		Ok(json!({ "points": net.at.len() }))
	})
	.menu("UV");
	r.add::<Merge, _, _>("uv.merge_by_distance", "Merge UVs by Distance", "Bring selected coordinates together that lie nearly at the same place.", |s, a| each(s, &a.objects, |w| Ok(json!({ "moved": weld(w, a.threshold)? })))).menu("UV");
	r.add::<Stitch, _, _>("uv.stitch", "Stitch", "Join islands along the selected edges.", |s, a| {
		let clear = a.clear_seams;
		let r = each(s, &[], |w| stitch(w, &a))?;
		if clear {
			let (_, id) = s.active_mesh()?;
			let m = s.doc.meshes.get_mut(id).unwrap();
			if let Some(b) = m.bools(attr::SEAM) {
				let mut v = b.to_vec();
				r["edges"].as_array().into_iter().flatten().filter_map(|e| e.as_u64()).for_each(|e| v[e as usize] = 0);
				m.set_attr(attr::SEAM, Domain::Edge, AttrData::Bool(v.into()));
			}
		}
		Ok(json!({ "edges": r["edges"].as_array().map_or(0, |l| l.len()), "islands_moved": r["islands_moved"] }))
	})
	.poll(in_edit_mode)
	.keys(&["uv:Alt+V"])
	.menu("UV");
	cmd!(Rip, "uv.rip", "Rip UVs", "Take the selected faces off their island and move them.", rip).keys(&["uv:V"]).drag(Drag::Vector("translate")).menu("UV");
	r.add::<Seams, _, _>("uv.seams_from_islands", "Seams from Islands", "Mark the borders of the islands as seams.", seams).menu("UV");
	r.add::<AutoSeams, _, _>("uv.auto_seams", "Automatic Seams", "Mark seams at steep edges, and where closed shapes have to be opened.", auto_seams).menu("UV");
	r.add::<Flip, _, _>("uv.flip", "Flip UVs", "Mirror the selected islands in place.", |s, a| {
		each(s, &a.objects, |w| {
			let i = w.islands();
			let mut n = 0;
			for k in w.chosen(&i)? {
				let area: f32 = w.tris(&i, k).iter().map(|t| (t[1] - t[0]).perp_dot(t[2] - t[0])).sum();
				if a.only_flipped && area >= 0.0 {
					continue;
				}
				let c = middle(w.corners(&i, k).map(|c| w.uv[c]));
				let f = match a.axis { Axis::Y => Vec2::new(1.0, -1.0), Axis::Both => Vec2::NEG_ONE, _ => Vec2::new(-1.0, 1.0) };
				w.move_island(&i, k, |p| c + (p - c) * f);
				n += 1;
			}
			Ok(json!({ "islands": n }))
		})
	})
	.menu("UV");
}

#[cfg(test)]
mod tests {
	use crate::{prim, testing::*};
	use glam::Vec2;
	#[test]
	fn together_with_the_mesh() {
		let count = |s: &r3d_core::Session| [attr::SEL_VERT, attr::SEL_EDGE, attr::SEL_FACE].map(|a| mesh(s).bools(a).map_or(0, |b| b.iter().filter(|x| **x != 0).count()));
		let mut s = session(&prim::grid(2.0, 4, 4));
		s.doc.active_scene_mut().tools.extra.insert("uv_sync".into(), true.into());
		run(&mut s, "uv.select_none", json!({}));
		assert_eq!(count(&s), [0, 0, 0]);
		run(&mut s, "uv.select", json!({ "box": [-0.1, -0.1, 0.3, 1.1] }));
		assert_eq!(count(&s), [10, 13, 4]);
		run(&mut s, "uv.transform", json!({ "translate": [0.0, 1.0] }));
		assert_eq!(mesh(&s).uvs().unwrap().iter().filter(|p| p.y > 1.01).count(), 8 + 16 - 3);
		s.doc.active_scene_mut().tools.select_vert = false;
		s.doc.active_scene_mut().tools.select_face = true;
		run(&mut s, "uv.select", json!({ "faces": [5] }));
		assert_eq!(count(&s), [4, 4, 1]);
	}
	#[test]
	fn pins_hold_islands() {
		let mut s = session(&prim::grid(2.0, 4, 4));
		run(&mut s, "uv.select", json!({ "corners": [0, 63 - 1] }));
		run(&mut s, "uv.pin", json!({}));
		run(&mut s, "uv.select", json!({ "corners": [0] }));
		run(&mut s, "uv.transform", json!({ "translate": [-1.0, -1.0] }));
		run(&mut s, "uv.unwrap", json!({ "only_pinned": true, "method": "conformal", "auto_cut": false }));
		// the whole square follows its two corners
		let m = mesh(&s);
		let uv = m.uvs().unwrap();
		assert!((uv[0] - Vec2::NEG_ONE).length() < 1e-5 && (uv[62] - Vec2::ONE).length() < 1e-5);
		let r = run(&mut s, "uv.stats", json!({}));
		assert!(r["stretch"].as_f64().unwrap() < 1.01, "{r}");
		run(&mut s, "uv.select_all", json!({}));
		run(&mut s, "uv.pin", json!({ "clear": true }));
		let old = mesh(&s).uvs().unwrap().to_vec();
		run(&mut s, "uv.unwrap", json!({ "only_pinned": true }));
		assert_eq!(old, mesh(&s).uvs().unwrap().to_vec());
	}
	use r3d_core::attr;
	use serde_json::json;
	#[test]
	fn joins_and_cuts() {
		// a cube whose faces lie alone, stitched together again along a ring of four
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "uv.lightmap_pack", json!({ "margin": 0.05 }));
		let r = run(&mut s, "uv.stats", json!({}));
		assert!(r["islands"] == 6 && r["overlap"] == 0.0 && r["stretch"].as_f64().unwrap() < 1.001, "{r}");
		run(&mut s, "uv.seams_from_islands", json!({}));
		assert_eq!(mesh(&s).bools(attr::SEAM).unwrap().iter().filter(|x| **x != 0).count(), 12);
		let m = mesh(&s);
		// one edge: the two faces meet
		let e = m.edges[m.corner_edges[8] as usize];
		run(&mut s, "uv.select", json!({ "verts": e }));
		run(&mut s, "uv.stitch", json!({}));
		let r = run(&mut s, "uv.stats", json!({}));
		assert!(r["islands"] == 5 && r["stretch"].as_f64().unwrap() < 1.001, "{r}");
		assert_eq!(mesh(&s).bools(attr::SEAM).unwrap().iter().filter(|x| **x != 0).count(), 11);
		run(&mut s, "uv.select", json!({ "faces": [2] }));
		run(&mut s, "uv.rip", json!({ "translate": [3, 0] }));
		assert_eq!(run(&mut s, "uv.stats", json!({}))["islands"], 6);
		run(&mut s, "uv.weld", json!({}));
		assert!(run(&mut s, "uv.stats", json!({}))["collapsed_triangles"] == 2);
	}
	#[test]
	fn selecting_and_moving() {
		let mut s = session(&prim::grid(2.0, 4, 4));
		run(&mut s, "uv.select", json!({ "box": [-0.1, -0.1, 0.3, 1.1] }));
		let n = |s: &r3d_core::Session| mesh(s).bools(attr::SEL_UV).map_or(64, |b| b.iter().filter(|x| **x != 0).count());
		// two columns of five points: 2 * (2 + 3 * 4 / 2 ...) corners
		assert_eq!(n(&s), 8 + 16);
		run(&mut s, "uv.select_less", json!({}));
		assert_eq!(n(&s), 8);
		run(&mut s, "uv.select_more", json!({}));
		assert_eq!(n(&s), 24);
		run(&mut s, "uv.select_less", json!({}));
		run(&mut s, "uv.transform", json!({ "translate": [-0.25, 0.0] }));
		let m = mesh(&s);
		assert_eq!(m.uvs().unwrap().iter().filter(|p| p.x == -0.25).count(), 8);
		run(&mut s, "uv.align", json!({ "axis": "x", "to": "value", "value": 0.0 }));
		run(&mut s, "uv.pin", json!({}));
		run(&mut s, "uv.select_all", json!({}));
		assert_eq!(n(&s), 64);
		run(&mut s, "uv.select_pinned", json!({}));
		assert_eq!(n(&s), 8);
		// a crooked line becomes straight
		run(&mut s, "uv.select", json!({ "corners": [0] }));
		run(&mut s, "uv.transform", json!({ "translate": [0.1, 0.0] }));
		run(&mut s, "uv.select", json!({ "box": [-0.01, -0.01, 0.11, 1.1] }));
		run(&mut s, "uv.straighten", json!({ "spacing": "even" }));
		let m = mesh(&s);
		let p: Vec<Vec2> = (0..64).filter(|&c| m.bools(attr::SEL_UV).unwrap()[c] != 0).map(|c| m.uvs().unwrap()[c]).collect();
		assert!(p.iter().all(|q| (q.x - 0.1 * (1.0 - q.y)).abs() < 1e-5), "{p:?}");
		run(&mut s, "uv.select_all", json!({}));
		run(&mut s, "uv.select_overlap", json!({}));
		assert_eq!(n(&s), 0);
		let v = json!({ "scale": [0.5, 0.5], "angle": 90.0, "center": [0, 0] });
		run(&mut s, "uv.select_all", json!({}));
		run(&mut s, "uv.transform", v);
		assert!((mesh(&s).uvs().unwrap()[63 - 1] - Vec2::new(-0.5, 0.5)).length() < 1e-5);
		run(&mut s, "uv.flip", json!({}));
		assert!(run(&mut s, "uv.stats", json!({}))["flipped_triangles"] == 0);
	}
}
