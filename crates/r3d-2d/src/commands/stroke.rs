//! stroke.*: everything that changes strokes.
use super::*;
use crate::boolean::{self, Op};
use crate::cuts::{self, Flat, Spot};
use crate::geo::{self, Knot, Path};
use crate::keys;
use crate::modify::ops::{parallel, subdivide_path, thin};
use r3d_core::command::Drag;
use serde_json::json;

macro_rules! args {
	($($(#[$a:meta])* $n:ident { $($(#[$f:meta])* $k:ident: $t:ty),* $(,)? })*) => { $(
		$(#[$a])*
		#[derive(Deserialize, JsonSchema, Default)]
		#[serde(default)]
		struct $n {
			#[serde(flatten)]
			pick: Pick,
			$($(#[$f])* $k: $t,)*
		}
	)* };
}
args! {
	Delete {
		/// Only the selected points; the rest stays connected
		points: bool,
		/// With points: leave a gap instead of connecting the neighbours
		split: bool,
	}
	Duplicate {
		/// Move the copies by this much
		translate: [f32; 3],
	}
	Transform {
		#[serde(flatten)]
		delta: Delta,
		/// Turn and scale every stroke about its own middle
		individual: bool,
		/// Scaling changes the line width too (default true)
		scale_width: Option<bool>,
		/// Reach of proportional editing on points, 0 = off
		falloff: f32,
		/// What the numbers are measured in: layer, drawing, world
		space: String,
	}
	Set {
		#[serde(flatten)]
		style: Style,
		/// New name
		name: Option<String>,
		/// Drawn part of the line: start, end (0 to 1)
		trim: Option<[f32; 2]>,
		/// Longest miter, in line widths
		miter_limit: Option<f32>,
		/// Slot in the drawing's list of materials
		material: Option<i32>,
	/// Show it
		visible: Option<bool>,
	}
	Thickness {
		/// Multiply the width
		factor: Option<f32>,
		/// Add to the width
		add: f32,
		/// Set the width everywhere, pressure removed
		value: Option<f32>,
	}
	Opacity {
		/// Multiply the opacity
		factor: Option<f32>,
		/// Set the opacity
		value: Option<f32>,
	}
	Paint {
		/// Colour for the points (all, or the selected ones)
		color: Option<Color>,
		/// How much of it, 0 to 1
		mix: Option<f32>,
		/// Take colours of single points off again
		clear: bool,
	}
	Smooth {
		/// 0 to 1
		factor: Option<f32>,
		/// Rounds
		repeat: Option<usize>,
		/// Smooth the place of the points (default true)
		position: Option<bool>,
		/// Smooth the line width
		thickness: bool,
		/// Smooth the opacity
		opacity: bool,
	}
	Simplify {
		/// How far the line may stray; 0 = 1/500 of its size
		tolerance: f32,
		/// points (leave some out), fit (Bezier curves), every_second
		mode: String,
	}
	Resample {
		/// Distance from point to point
		step: f32,
		/// Number of points instead of a distance
		count: usize,
	}
	Subdivide {
		/// Rounds; each doubles the points
		#[schemars(range(max = 10))]
		cuts: Option<usize>,
		/// Round the corners off
		smooth: bool,
	}
	Close {
		/// false opens the strokes
	/// Closed or open; empty = as it was
		closed: Option<bool>,
	}
	Join {
		/// Connect to one line even over gaps (default true); false: one stroke of several contours
		connect: Option<bool>,
		/// Close the result
		close: bool,
	}
	Split {
		/// Places from 0 to 1 along the stroke; empty = the selected points
		at: Vec<f32>,
	}
	Cut {
		/// Start of the cutting line
		from: [f32; 2],
		/// End of the cutting line
		to: [f32; 2],
		/// Cutting line of several points instead
		path: Vec<[f32; 2]>,
	}
	Order {
		/// front, back, forward, backward
		to: String,
	}
	Align {
		/// left, center, right, top, middle, bottom
		to: String,
		/// selection, canvas, last (the front-most one stays)
		relative: String,
	}
	Distribute {
		/// x, y
		axis: String,
		/// Space between the strokes; default: the outer ones stay
		gap: Option<f32>,
	}
	Outline {
		/// Keep the line as well
		keep: bool,
	}
	Boolean {
		/// union, subtract, intersect, exclude
		op: String,
		/// Keep the originals
		keep: bool,
	}
	Offset {
		/// Outwards (+) or inwards (-); open lines move to the left (+) or right (-)
		distance: f32,
		/// round, miter, bevel
		corners: String,
		/// Keep the original
		copy: bool,
	}
	Curve {
		/// How far the curve may stray; 0 = 1/1000 of its size
		tolerance: f32,
		/// Turns sharper than this many degrees stay corners
		corner: Option<f32>,
	}
	Plain {}
	MoveTo {
		/// Layer that takes the strokes; a new one is made when it is missing
		target: String,
	}
	SetPoints {
		/// New points: [x, y] or [x, y, z]
		points: Vec<Vec<f32>>,
		/// Width factor for each point
		pressure: Vec<f32>,
		/// Bezier handles for each point: [left x, y, right x, y]
		handles: Vec<[f32; 4]>,
	/// Join the last point to the first
		closed: Option<bool>,
	}
	Handles {
		/// auto (smooth), corner (no handles), aligned
		kind: String,
	}
	Operator {
		/// Any drawing modifier: trim, repeat, round, zigzag, wiggle, offset_path, twist, pucker, dash ...
		kind: String,
	/// Name in the stack; default: that of the kind
		name: String,
		/// Settings by name, see defs.list {kind: modifier, id: draw_...}
		params: Settings,
	}
	RemoveOperator {
		/// Name in the list; empty = all
	/// Name of the operator in the stack
		name: String,
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Trim {
	#[serde(flatten)]
	on: On,
	/// Point on the piece to take out
	at: [f32; 2],
	/// How far the line may be from it
	radius: Option<f32>,
	/// Lines of all layers cut, not only those of the same one
	all_layers: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Paste {
	#[serde(flatten)]
	on: On,
	/// Put them into these drawings of the layer: current, selected, all
	frames: String,
	/// Behind the strokes that are there
	behind: bool,
	/// Move by
	translate: [f32; 3],
}
/// Strokes copied with stroke.copy.
#[derive(Default)]
struct Clip(Vec<Stroke>);

/// Edit the points of the chosen strokes as paths. Live shapes become plain.
fn edit_paths(s: &mut Session, p: &Pick, mut f: impl FnMut(&mut Path, &Stroke)) -> Result<Json> {
	let mut pts = (0, 0);
	let n = edit(s, p, |s| {
		pts.0 += s.points.len();
		settle(s);
		let mut v = geo::paths(s);
		v.iter_mut().for_each(|q| f(q, s));
		v.retain(|q| !q.knots.is_empty());
		geo::set_paths(s, &v);
		pts.1 += s.points.len();
		Ok(true)
	})?;
	Ok(json!({ "strokes": n, "points_before": pts.0, "points": pts.1 }))
}
/// Only some points selected?
fn partial(q: &[Path]) -> bool {
	let mut k = q.iter().flat_map(|q| &q.knots).map(|k| k.sel);
	let first = k.clone().any(|x| x);
	first && k.any(|x| !x)
}
fn middle(v: &[(Vec3, Vec3)]) -> Vec3 {
	let b = v.iter().fold((Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
	(b.0 + b.1) * 0.5
}
/// Move a whole stroke: live shapes keep their settings and get a new placement.
pub fn place(s: &mut Stroke, m: &Mat4, width: bool) {
	if s.kind.is_empty() && s.modifiers.is_empty() {
		let w = (s.width, s.dash.clone());
		settle(s);
		eval::transform(s, m);
		if !width {
			(s.width, s.dash) = w;
		}
		return;
	}
	let a = *m * eval::placement(s);
	let (x, y) = (a.x_axis.truncate().truncate(), a.y_axis.truncate().truncate());
	let sx = x.length().max(1e-9);
	s.rotation = x.y.atan2(x.x);
	s.scale = Vec2::new(sx, x.perp_dot(y) / sx);
	s.location = a.transform_point3(s.pivot) - s.pivot;
}
fn one_name(s: &Stroke) -> Stroke {
	Stroke { name: String::new(), ..s.clone() }
}
/// Pieces as strokes with the look of the original; the first keeps its name.
fn like(s: &Stroke, v: Vec<Path>) -> Vec<Stroke> {
	v.into_iter()
		.enumerate()
		.map(|(i, q)| {
			let mut t = if i == 0 { s.clone() } else { one_name(s) };
			// arrays are rebuilt from the knots
			geo::set_paths(&mut t, std::slice::from_ref(&q));
			t.cyclic = q.closed;
			t
		})
		.collect()
}
/// Put new strokes in the place of those that were changed.
pub fn replace(v: &mut Vec<Stroke>, mut new: Vec<(usize, Vec<Stroke>)>) -> usize {
	new.sort_by_key(|x| std::cmp::Reverse(x.0));
	let n = new.iter().map(|x| x.1.len()).sum();
	for (i, l) in new {
		v.splice(i..=i, l);
	}
	n
}

fn join(list: &[Stroke], close: bool) -> Stroke {
	let base = list[0].clone();
	let all: Vec<Path> = list
		.iter()
		.flat_map(|s| {
			let k = if s.width > 0.0 && base.width > 0.0 { s.width / base.width } else { 1.0 };
			geo::paths(s).into_iter().map(move |mut q| {
				q.knots.iter_mut().for_each(|x| (x.w, x.a) = (x.w * k, x.a * s.alpha));
				q
			})
		})
		.collect();
	let (mut rest, closed): (Vec<Path>, Vec<Path>) = all.into_iter().partition(|q| !q.closed);
	let mut out = closed;
	if !rest.is_empty() {
		let mut cur = rest.remove(0);
		while !rest.is_empty() {
			let end = |q: &Path, last: bool| if last { q.knots[q.knots.len() - 1].p } else { q.knots[0].p };
			// (distance, number, turn the other one, put it before)
			let mut best = (f32::MAX, 0, false, false);
			for (i, q) in rest.iter().enumerate() {
				for (turn, before, d) in [(false, false, end(&cur, true).distance(end(q, false))), (true, false, end(&cur, true).distance(end(q, true))), (false, true, end(&cur, false).distance(end(q, true))), (true, true, end(&cur, false).distance(end(q, false)))] {
					if d < best.0 {
						best = (d, i, turn, before);
					}
				}
			}
			let mut q = rest.remove(best.1);
			if best.2 {
				q.reverse();
			}
			let (mut a, mut b) = if best.3 { (q, cur) } else { (cur, q) };
			if best.0 < 1e-5 && a.knots.len() > 1 {
				let k = a.knots.pop().unwrap();
				b.knots[0].l = k.l;
			}
			a.knots.append(&mut b.knots);
			cur = a;
		}
		if close && cur.knots.len() > 2 {
			let n = cur.knots.len();
			if cur.knots[0].p.distance(cur.knots[n - 1].p) < 1e-5 {
				let k = cur.knots.pop().unwrap();
				cur.knots[0].l = k.l;
			}
			cur.closed = true;
		}
		out.insert(0, cur);
	}
	let mut s = Stroke { alpha: 1.0, ..base };
	s.groups.clear();
	if out.iter().any(|q| q.closed) && out.iter().any(|q| !q.closed) {
		// contours of one stroke are all closed or all open: open the closed ones where they start
		for q in out.iter_mut().filter(|q| q.closed) {
			let k = q.knots[0].clone();
			q.knots.push(k);
			q.closed = false;
		}
	}
	geo::set_paths(&mut s, &out);
	s
}

/// The area a stroke stands for in boolean operations.
fn area(s: &Stroke, tol: f32) -> boolean::Contours {
	if s.fill || s.cyclic || !s.stroke { boolean::area_of(s, tol) } else { boolean::line_area(s, tol) }
}

fn trim(s: &mut Session, a: Trim) -> Result<Json> {
	let (_, id) = drawing_of(s, &a.on.object)?;
	let t = now(s);
	let d = s.doc.drawings.get(id).unwrap();
	let li = writable(d, &a.on.layer)?;
	let c = Ctx::new(&s.doc, d, t);
	let l = &d.layers[li];
	let fi = frame_of(l, a.on.frame, t).ok_or_else(|| anyhow!("the layer has no drawing at this frame"))?;
	let v: Vec<Stroke> = l.frames[fi].strokes.iter().map(settled).collect();
	let at = Vec2::from(a.at);
	let radius = a.radius.unwrap_or(0.05);
	let tol = |s: &Stroke| boolean::extent(s) * 2e-4;
	let mut best: Option<(f32, usize, usize, Spot)> = None;
	for (i, x) in v.iter().enumerate().filter(|x| x.1.visible && x.1.stroke) {
		for (k, q) in geo::paths(x).iter().enumerate() {
			if let Some((d, p)) = Flat::new(q, tol(x)).nearest(at)
				&& d <= radius + x.width * 0.5
				&& best.is_none_or(|b| d <= b.0)
			{
				best = Some((d, i, k, p));
			}
		}
	}
	let Some((_, i, k, here)) = best else { bail!("no line within {radius} of this point") };
	let paths = geo::paths(&v[i]);
	let q = &paths[k];
	let f = Flat::new(q, tol(&v[i]));
	let mut cutters: Vec<Flat> = v.iter().enumerate().flat_map(|(j, x)| geo::paths(x).into_iter().enumerate().filter(move |(m, _)| (j, *m) != (i, k)).map(|(_, q)| Flat::new(&q, tol(x))).collect::<Vec<_>>()).collect();
	if a.all_layers {
		let home = eval::layer_matrix(&c, l).inverse();
		for (lj, o) in d.layers.iter().enumerate().filter(|(j, o)| *j != li && !o.group && eval::shows(d, o)) {
			let _ = lj;
			let m = home * eval::layer_matrix(&c, o);
			for x in eval::strokes_at(o, t).iter() {
				let mut x = settled(x);
				eval::transform(&mut x, &m);
				cutters.extend(geo::paths(&x).iter().map(|q| Flat::new(q, tol(&x))));
			}
		}
	}
	let mut at: Vec<f32> = cutters.iter().flat_map(|c| cuts::crossings(&f, c)).chain(cuts::self_crossings(&f, q.closed)).map(|c| c.0 as f32 + c.1).collect();
	at.sort_by(f32::total_cmp);
	at.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
	let x = here.0 as f32 + here.1;
	let (before, after) = (at.iter().rev().find(|c| **c < x).copied(), at.iter().find(|c| **c > x).copied());
	let spot = |c: f32| { let i = (c.floor() as usize).min(q.segs() - 1); (i, c - i as f32) };
	let mut left = if q.closed {
		if at.len() < 2 {
			Vec::new()
		} else {
			let (a, b) = (before.unwrap_or(at[at.len() - 1]), after.unwrap_or(at[0]));
			// the first piece starts at the smaller cut
			let mut p = cuts::split(q, &[spot(a), spot(b)]);
			p.remove((a > b) as usize);
			p
		}
	} else {
		let c: Vec<Spot> = before.into_iter().chain(after).map(spot).collect();
		let mut p = cuts::split(q, &c);
		p.remove(before.is_some() as usize);
		p
	};
	let removed_all = left.is_empty();
	let mut others = paths.clone();
	others.remove(k);
	left.extend(others);
	let made = like(&v[i], left);
	let n = made.len();
	let list = &mut s.doc.drawings.get_mut(id).unwrap().layers[li].frames[fi].strokes;
	list.splice(i..=i, made);
	Ok(json!({ "stroke": i, "pieces": n, "whole": removed_all }))
}

fn transform(s: &mut Session, a: &Transform) -> Result<Json> {
	let (o, _) = drawing_of(s, &a.pick.on.object)?;
	let (id, list) = sites(s, &a.pick)?;
	// from every layer to the space the numbers are in
	let mut out: Vec<Mat4> = Vec::new();
	for x in &list {
		let d = s.doc.drawings.get(id).unwrap();
		out.push(match a.space.as_str() {
			"" | "layer" => Mat4::IDENTITY,
			"drawing" => eval::layer_matrix(&Ctx { object: o, ..Ctx::new(&s.doc, d, now(s)) }, &d.layers[x.layer]),
			"world" => to_layer(s, o, id, x.layer).inverse(),
			x => bail!("space: '{x}' is not one of layer, drawing, world"),
		});
	}
	let d = s.doc.drawings.get_mut(id).unwrap();
	let mut boxes = Vec::new();
	let corners = |m: &Mat4, b: (Vec3, Vec3)| (0..8).map(|i| m.transform_point3(Vec3::new([b.0.x, b.1.x][i & 1], [b.0.y, b.1.y][i >> 1 & 1], [b.0.z, b.1.z][i >> 2]))).fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(p), b.1.max(p)));
	for (x, l) in list.iter().zip(&out) {
		for i in &x.strokes {
			let t = settled(&d.layers[x.layer].frames[x.frame].strokes[*i]);
			let q = geo::paths(&t);
			if partial(&q) {
				boxes.extend(q.iter().flat_map(|q| &q.knots).filter(|k| k.sel).map(|k| l.transform_point3(k.p)).map(|p| (p, p)));
			} else {
				boxes.extend(geo::tight(&t).map(|b| if *l == Mat4::IDENTITY { b } else { corners(l, b) }));
			}
		}
	}
	let c = middle(&boxes);
	let width = a.scale_width.unwrap_or(true);
	let mut n = 0;
	for (x, l) in list.iter().zip(&out) {
		let back = l.inverse();
		for i in &x.strokes {
			let t = &mut d.layers[x.layer].frames[x.frame].strokes[*i];
			n += 1;
			let own = if a.individual { geo::tight(&settled(t)).map(|b| l.transform_point3((b.0 + b.1) * 0.5)).unwrap_or(c) } else { c };
			let mut m = a.delta.matrix(own);
			if *l != Mat4::IDENTITY {
				m = back * m * *l;
			}
			if t.kind.is_empty() && partial(&geo::paths(t)) {
				settle(t);
				let mut v = geo::paths(t);
				let on: Vec<Vec3> = v.iter().flat_map(|q| &q.knots).filter(|k| k.sel).map(|k| k.p).collect();
				for k in v.iter_mut().flat_map(|q| &mut q.knots) {
					if k.sel {
						k.map(|p| m.transform_point3(p));
					} else if a.falloff > 0.0 {
						let d = on.iter().map(|p| p.distance(k.p)).fold(f32::MAX, f32::min);
						let u = (1.0 - d / a.falloff).max(0.0);
						let f = u * u * (3.0 - 2.0 * u);
						if f > 0.0 {
							k.map(|p| p.lerp(m.transform_point3(p), f));
						}
					}
				}
				geo::set_paths(t, &v);
			} else {
				place(t, &m, width);
			}
		}
	}
	Ok(json!({ "strokes": n }))
}

pub fn register(r: &mut Registry) {
	r.add::<Delete, _, _>("stroke.delete", "Delete Strokes", "Delete strokes, or only their selected points.", |s, a| {
		if !a.points {
			let n: usize = edit_lists(s, &a.pick, |v, l| {
				let mut i = 0;
				v.retain(|_| {
					i += 1;
					l.binary_search(&(i - 1)).is_err()
				});
				Ok(l.len())
			})?
			.into_iter()
			.sum();
			return Ok(json!({ "strokes": n }));
		}
		let mut points = 0;
		edit_lists(s, &a.pick, |v, l| {
			let new = l
				.iter()
				.map(|i| {
					let t = settled(&v[*i]);
					let mut out = Vec::new();
					for q in geo::paths(&t) {
						points += q.knots.iter().filter(|k| k.sel).count();
						if !a.split {
							out.push(Path { knots: q.knots.into_iter().filter(|k| !k.sel).collect(), closed: q.closed });
							continue;
						}
						let n = q.knots.len();
						let first = if q.closed { q.knots.iter().position(|k| k.sel).unwrap_or(0) } else { 0 };
						if q.closed && !q.knots[first].sel {
							out.push(q);
							continue;
						}
						let mut run: Vec<Knot> = Vec::new();
						for j in 0..n {
							let k = &q.knots[(first + j) % n];
							if k.sel {
								out.push(Path { knots: std::mem::take(&mut run), closed: false });
							} else {
								run.push(k.clone());
							}
						}
						out.push(Path { knots: run, closed: false });
					}
					out.retain(|q| !q.knots.is_empty());
					let made = if a.split { like(&t, out) } else if out.is_empty() { Vec::new() } else { let mut t = t; geo::set_paths(&mut t, &out); vec![t] };
					(*i, made)
				})
				.collect();
			replace(v, new);
			Ok(())
		})?;
		Ok(json!({ "points": points }))
	})
	.keys(&["drawing:X", "drawing:Delete"])
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<Duplicate, _, _>("stroke.duplicate", "Duplicate Strokes", "Copy strokes in place and select the copies.", |s, a| {
		let m = Mat4::from_translation(a.translate.into());
		let n: usize = edit_lists(s, &a.pick, |v, l| {
			let mut c: Vec<Stroke> = l.iter().map(|i| v[*i].clone()).collect();
			v.iter_mut().for_each(|s| s.selected = false);
			for x in &mut c {
				x.selected = true;
				place(x, &m, true);
				if !x.name.is_empty() {
					x.name = unique(&x.name, v.iter().map(|s| s.name.as_str()));
				}
				v.push(x.clone());
			}
			Ok(c.len())
		})?
		.into_iter()
		.sum();
		Ok(json!({ "strokes": n }))
	})
	.keys(&["drawing:Shift+D"])
	.menu("Stroke")
	.drag(Drag::Vector("translate"))
	.poll(has_drawing);

	r.add::<Transform, _, _>("stroke.transform", "Transform Strokes", "Move, turn and scale strokes or their selected points in the drawing plane. Live shapes keep their settings.", |s, a| {
		transform(s, &a)
	})
	.menu("Stroke")
	.poll(has_drawing);
	r.add::<Transform, _, _>("drawing.transform", "Transform Strokes in the Scene", "Move, turn and scale strokes or their selected points along the axes of the world.", |s, mut a| {
		if a.space.is_empty() {
			a.space = "world".into();
		}
		transform(s, &a)
	})
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<Set, _, _>("stroke.set", "Stroke Style", "Colours, width, caps, dashes and other looks of strokes. Only what is given changes.", |s, a| {
		let doc = s.doc.clone();
		let (id, list) = sites(s, &a.pick)?;
		let mut names = Vec::new();
		let mut renamed = Vec::new();
		let d = s.doc.drawings.get_mut(id).unwrap();
		for x in list {
			let l = &mut d.layers[x.layer];
			let v = &mut l.frames[x.frame].strokes;
			for i in x.strokes {
				if let Some(n) = &a.name {
					let new = if n.is_empty() { String::new() } else { unique(n, v.iter().enumerate().filter(|y| y.0 != i).map(|y| y.1.name.as_str())) };
					if new != v[i].name && !v[i].name.is_empty() && !new.is_empty() {
						renamed.push((keys::stroke(&l.name, x.frame, &v[i].name), keys::stroke(&l.name, x.frame, &new)));
					}
					v[i].name = new;
				}
				let t = &mut v[i];
				a.style.apply(&doc, t)?;
				if let Some([p, q]) = a.trim {
					(t.trim_start, t.trim_end) = (p.clamp(0.0, 1.0), q.clamp(0.0, 1.0));
				}
				t.miter_limit = a.miter_limit.unwrap_or(t.miter_limit).max(1.0);
				t.material = a.material.unwrap_or(t.material);
				t.visible = a.visible.unwrap_or(t.visible);
				names.push(if t.name.is_empty() { json!(i) } else { json!(t.name) });
			}
		}
		for (from, to) in renamed {
			keys::renamed(&mut s.doc, id, &from, &to);
		}
		Ok(json!({ "strokes": names }))
	})
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<Thickness, _, _>("stroke.thickness", "Stroke Thickness", "Make lines thicker or thinner, or only the selected points.", |s, a| {
		let n = edit(s, &a.pick, |t| {
			let mut v = geo::paths(t);
			if t.kind.is_empty() && partial(&v) {
				let w = t.width.max(1e-9);
				for k in v.iter_mut().flat_map(|q| &mut q.knots).filter(|k| k.sel) {
					k.w = a.value.map_or(k.w * a.factor.unwrap_or(1.0) + a.add / w, |x| x / w).max(0.0);
				}
				geo::set_paths(t, &v);
			} else if let Some(x) = a.value {
				(t.width, t.pressure) = (x.max(0.0), Default::default());
			} else {
				t.width = (t.width * a.factor.unwrap_or(1.0) + a.add).max(0.0);
			}
			Ok(true)
		})?;
		Ok(json!({ "strokes": n }))
	})
	.keys(&["drawing:Alt+S"])
	.menu("Stroke")
	.drag(Drag::Factor("factor"))
	.poll(has_drawing);
	r.add::<Opacity, _, _>("stroke.opacity", "Stroke Opacity", "Fade lines, or only their selected points.", |s, a| {
		let n = edit(s, &a.pick, |t| {
			let mut v = geo::paths(t);
			if t.kind.is_empty() && partial(&v) {
				for k in v.iter_mut().flat_map(|q| &mut q.knots).filter(|k| k.sel) {
					k.a = a.value.unwrap_or(k.a * a.factor.unwrap_or(1.0)).clamp(0.0, 1.0);
				}
				geo::set_paths(t, &v);
			} else {
				t.alpha = a.value.unwrap_or(t.alpha * a.factor.unwrap_or(1.0)).clamp(0.0, 1.0);
			}
			Ok(true)
		})?;
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke")
	.drag(Drag::Factor("value"))
	.poll(has_drawing);
	r.add::<Paint, _, _>("stroke.paint_points", "Colour Points", "Give points their own colours, mixed over the colour of the line.", |s, a| {
		let c = match &a.color {
			Some(c) => c.need()?,
			None if a.clear => Vec4::ZERO,
			None => bail!("give a color"),
		};
		let mix = a.mix.unwrap_or(1.0).clamp(0.0, 1.0);
		edit_paths(s, &a.pick, |q, t| {
			let some = partial(std::slice::from_ref(q));
			for k in q.knots.iter_mut().filter(|k| k.sel || !some) {
				// the fourth number is how much the point's colour covers that of the line
				k.c = if a.clear { Vec4::ZERO } else { let from = if k.c.w > 0.0 { k.c } else { t.stroke_color.truncate().extend(0.0) }; from.lerp(c, mix) };
			}
		})
	})
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<Smooth, _, _>("stroke.smooth", "Smooth Strokes", "Take the tremor out of lines.", |s, a| {
		edit_paths(s, &a.pick, |q, _| {
			let some = partial(std::slice::from_ref(q));
			let old = q.clone();
			q.smooth(a.factor.unwrap_or(0.5).clamp(0.0, 1.0), a.repeat.unwrap_or(4).min(1000), a.position.unwrap_or(true), a.thickness, a.opacity);
			if some {
				q.knots.iter_mut().zip(old.knots).filter(|x| !x.0.sel).for_each(|(k, o)| *k = o);
			}
		})
	})
	.menu("Stroke/Points")
	.drag(Drag::Factor("factor"))
	.wheel("repeat")
	.poll(has_drawing);
	r.add::<Simplify, _, _>("stroke.simplify", "Simplify Strokes", "Fewer points for nearly the same line.", |s, a| {
		if !matches!(a.mode.as_str(), "" | "points" | "fit" | "every_second") {
			bail!("mode: '{}' is not one of points, fit, every_second", a.mode);
		}
		edit_paths(s, &a.pick, |q, t| {
			let tol = if a.tolerance > 0.0 { a.tolerance } else { boolean::extent(t) / 500.0 };
			match a.mode.as_str() {
				"fit" => *q = geo::fit_path(q, tol, 0.9),
				"every_second" => {
					let (n, open) = (q.knots.len(), !q.closed);
					let mut i = 0;
					q.knots.retain(|_| { i += 1; n < 4 || i % 2 == 1 || (open && i == n) });
				}
				_ => *q = thin(q, tol, if t.stroke { t.width } else { 0.0 }),
			}
		})
	})
	.menu("Stroke/Points")
	.drag(Drag::Length("tolerance"))
	.poll(has_drawing);
	r.add::<Resample, _, _>("stroke.resample", "Resample Strokes", "Points at even distances along the line.", |s, a| {
		if a.step <= 0.0 && a.count == 0 {
			bail!("give a step or a count");
		}
		edit_paths(s, &a.pick, |q, t| {
			let f = q.flat(boolean::extent(t) * 1e-4);
			*q = if a.count > 0 { f.spread(if q.closed { a.count.max(3) } else { a.count.max(2) - 1 }.min(1_000_000)) } else { f.resample(a.step) };
		})
	})
	.menu("Stroke/Points")
	.poll(has_drawing);
	r.add::<Subdivide, _, _>("stroke.subdivide", "Subdivide Strokes", "Points between the points.", |s, a| edit_paths(s, &a.pick, |q, _| subdivide_path(q, a.cuts.unwrap_or(1).min(8), a.smooth))).menu("Stroke/Points").wheel("cuts").poll(has_drawing);
	r.add::<Close, _, _>("stroke.close", "Close Strokes", "Connect the end with the start, or open closed strokes.", |s, a| {
		let on = a.closed.unwrap_or(true);
		let n = edit(s, &a.pick, |t| {
			if t.kind.is_empty() && t.cyclic != on && t.points.len() > 2 {
				let mut v = geo::paths(t);
				for q in v.iter_mut().filter(|q| q.knots.len() > 3 && on) {
					// ends that meet become one point
					let n = q.knots.len();
					if q.knots[0].p.distance(q.knots[n - 1].p) < 1e-5 {
						let k = q.knots.pop().unwrap();
						q.knots[0].l = k.l;
					}
				}
				v.iter_mut().for_each(|q| q.closed = on);
				geo::set_paths(t, &v);
				t.cyclic = on;
				return Ok(true);
			}
			Ok(false)
		})?;
		Ok(json!({ "strokes": n }))
	})
	.keys(&["drawing:F"])
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<Join, _, _>("stroke.join", "Join Strokes", "Make one stroke of several: end to end, or as contours of one shape (holes).", |s, a| {
		let out = edit_lists(s, &a.pick, |v, l| {
			if l.len() < 2 {
				bail!("select at least two strokes");
			}
			let list: Vec<Stroke> = l.iter().map(|i| settled(&v[*i])).collect();
			let new = if a.connect.unwrap_or(!list.iter().all(|s| s.cyclic)) {
				join(&list, a.close)
			} else {
				let mut t = Stroke { fill_rule: FillRule::EvenOdd, ..list[0].clone() };
				t.groups.clear();
				let mut q: Vec<Path> = list.iter().flat_map(geo::paths).collect();
				let closed = q.iter().any(|q| q.closed) || a.close;
				q.iter_mut().for_each(|q| q.closed = closed);
				geo::set_paths(&mut t, &q);
				t
			};
			let n = (new.points.len(), new.contours.len() + 1);
			let new = replace(v, l.iter().enumerate().map(|(k, i)| (*i, if k == 0 { vec![new.clone()] } else { Vec::new() })).collect());
			Ok(json!({ "points": n.0, "contours": n.1, "strokes": new }))
		})?;
		Ok(json!({ "joined": out }))
	})
	.keys(&["drawing:Ctrl+J"])
	.menu("Stroke")
	.poll(has_drawing);
	r.add::<Plain, _, _>("stroke.separate", "Separate Contours", "Make a stroke of every contour of a shape.", |s, a| {
		let n: usize = edit_lists(s, &a.pick, |v, l| {
			let new = l.iter().map(|i| { let t = settled(&v[*i]); (*i, like(&t, geo::paths(&t))) }).collect();
			Ok(replace(v, new))
		})?
		.into_iter()
		.sum();
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke")
	.poll(has_drawing);
	r.add::<Split, _, _>("stroke.split", "Split Strokes", "Cut strokes apart at the selected points, or at places along them.", |s, a| {
		let n: usize = edit_lists(s, &a.pick, |v, l| {
			let new = l
				.iter()
				.map(|i| {
					let t = settled(&v[*i]);
					let tol = boolean::extent(&t) * 1e-4;
					let pieces: Vec<Path> = geo::paths(&t)
						.iter()
						.flat_map(|q| {
							let at = if a.at.is_empty() { cuts::selected(q) } else { spots(q, &a.at, tol) };
							cuts::split(q, &at)
						})
						.collect();
					(*i, like(&t, pieces))
				})
				.collect();
			Ok(replace(v, new))
		})?
		.into_iter()
		.sum();
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke")
	.poll(has_drawing);
	r.add::<Cut, _, _>("stroke.cut", "Cut Strokes", "Cut strokes along a line; filled shapes fall into closed parts.", |s, a| {
		let line: Vec<Vec2> = if a.path.is_empty() { vec![a.from.into(), a.to.into()] } else { a.path.iter().map(|p| Vec2::from(*p)).collect() };
		if line.len() < 2 || line[0] == line[line.len() - 1] || line.iter().any(|p| !p.is_finite()) {
			bail!("the cutting line needs two different ends");
		}
		let knife = Path::new(line.iter().map(|p| p.extend(0.0)), false);
		let k = Flat::new(&knife, 1.0);
		let mut count = 0;
		edit_lists(s, &a.pick, |v, l| {
			let mut new = Vec::new();
			for i in l {
				let t = settled(&v[*i]);
				let tol = boolean::extent(&t) * 1e-4;
				if t.fill && t.cyclic {
					let all = boolean::area_of(&t, tol);
					let half = one_side(&line, &all);
					let (x, y) = (boolean::combine(&all, &half, Op::Intersect), boolean::combine(&all, &half, Op::Subtract));
					if !x.is_empty() && !y.is_empty() {
						let fit = if t.handles.is_empty() { 0.0 } else { tol * 5.0 };
						// parts that do not hang together become shapes of their own
						let parts: Vec<Stroke> = [x, y].iter().flat_map(|c| islands(c)).enumerate().map(|(n, c)| { let b = boolean::shape(&c, &t, boolean::height(&t), fit); if n == 0 { b } else { one_name(&b) } }).collect();
						count += 1;
						new.push((*i, parts));
					}
					continue;
				}
				let paths = geo::paths(&t);
				let mut hit = false;
				let pieces: Vec<Path> = paths
					.iter()
					.flat_map(|q| {
						let at = cuts::crossings(&Flat::new(q, tol), &k);
						hit |= !at.is_empty();
						cuts::split(q, &at)
					})
					.collect();
				if hit {
					count += 1;
					new.push((*i, like(&t, pieces)));
				}
			}
			replace(v, new);
			Ok(())
		})?;
		if count == 0 {
			bail!("the line crosses none of the strokes");
		}
		Ok(json!({ "cut": count }))
	})
	.keys(&["drawing:K"])
	.menu("Stroke")
	.poll(has_drawing);
	r.add::<Trim, _, _>("stroke.trim", "Trim to Crossings", "Take out the piece of a line at this point, up to where other lines cross it.", trim).menu("Stroke").drag(Drag::Point("at")).poll(has_drawing);

	r.add::<Plain, _, _>("stroke.reverse", "Reverse Strokes", "Swap start and end.", |s, a| edit_paths(s, &a.pick, |q, _| q.reverse())).menu("Stroke").poll(has_drawing);
	r.add::<Order, _, _>("stroke.order", "Arrange Strokes", "Bring strokes to the front, send them to the back, or one step.", |s, a| {
		if !matches!(a.to.as_str(), "" | "front" | "back" | "forward" | "backward") {
			bail!("to: '{}' is not one of front, back, forward, backward", a.to);
		}
		let out = edit_lists(s, &a.pick, |v, l| {
			let n = v.len();
			let mut on: Vec<bool> = (0..n).map(|i| l.binary_search(&i).is_ok()).collect();
			match a.to.as_str() {
				"forward" => (0..n.saturating_sub(1)).rev().for_each(|i| if on[i] && !on[i + 1] { v.swap(i, i + 1); on.swap(i, i + 1) }),
				"backward" => (1..n).for_each(|i| if on[i] && !on[i - 1] { v.swap(i, i - 1); on.swap(i, i - 1) }),
				to => {
					let all = std::mem::take(v);
					let (mut x, mut y): (Vec<_>, Vec<_>) = all.into_iter().zip(on.iter().copied()).partition(|x| x.1);
					if to == "back" { x.append(&mut y) } else { y.append(&mut x); x = y }
					on = x.iter().map(|x| x.1).collect();
					*v = x.into_iter().map(|x| x.0).collect();
				}
			}
			Ok((0..n).filter(|i| on[*i]).collect::<Vec<_>>())
		})?;
		Ok(json!({ "indices": out }))
	})
	.menu("Stroke/Arrange")
	.poll(has_drawing);

	r.add::<Align, _, _>("stroke.align", "Align Strokes", "Line strokes up at an edge or their middles.", |s, a| {
		let (id, list) = sites(s, &a.pick)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let boxes: Vec<Vec<(Vec3, Vec3)>> = list.iter().map(|x| x.strokes.iter().map(|i| geo::tight(&settled(&d.layers[x.layer].frames[x.frame].strokes[*i])).unwrap_or_default()).collect()).collect();
		let whole = match a.relative.as_str() {
			"" | "selection" => boxes.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1))),
			"canvas" => ((-d.canvas * 0.5).extend(0.0), (d.canvas * 0.5).extend(0.0)),
			"last" => *boxes.iter().flatten().last().unwrap(),
			x => bail!("relative: '{x}' is not one of selection, canvas, last"),
		};
		let shift = |b: (Vec3, Vec3)| -> Result<Vec3> {
			let (lo, hi, mid) = (whole.0 - b.0, whole.1 - b.1, (whole.0 + whole.1 - b.0 - b.1) * 0.5);
			Ok(match a.to.as_str() {
				"left" => Vec3::X * lo.x,
				"right" => Vec3::X * hi.x,
				"" | "center" => Vec3::X * mid.x,
				"bottom" => Vec3::Y * lo.y,
				"top" => Vec3::Y * hi.y,
				"middle" => Vec3::Y * mid.y,
				x => bail!("to: '{x}' is not one of left, center, right, top, middle, bottom"),
			})
		};
		let mut n = 0;
		for (x, b) in list.iter().zip(&boxes) {
			for (i, b) in x.strokes.iter().zip(b) {
				let m = Mat4::from_translation(shift(*b)?);
				place(&mut d.layers[x.layer].frames[x.frame].strokes[*i], &m, true);
				n += 1;
			}
		}
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke/Arrange")
	.poll(has_drawing);
	r.add::<Distribute, _, _>("stroke.distribute", "Distribute Strokes", "Even spaces between strokes.", |s, a| {
		let axis = match a.axis.as_str() {
			"" | "x" => 0,
			"y" => 1,
			x => bail!("axis: '{x}' is neither x nor y"),
		};
		let mut n = 0;
		edit_lists(s, &a.pick, |v, l| {
			if l.len() < 2 {
				bail!("select at least two strokes");
			}
			let mut b: Vec<(usize, f32, f32)> = l.iter().map(|i| { let t = geo::tight(&settled(&v[*i])).unwrap_or_default(); (*i, t.0[axis], t.1[axis]) }).collect();
			b.sort_by(|x, y| (x.1 + x.2).total_cmp(&(y.1 + y.2)));
			let sizes: f32 = b.iter().map(|x| x.2 - x.1).sum();
			let gap = a.gap.unwrap_or((b[b.len() - 1].2 - b[0].1 - sizes) / (b.len() - 1) as f32);
			let mut at = b[0].1;
			for (i, lo, hi) in b {
				let mut m = Vec3::ZERO;
				m[axis] = at - lo;
				place(&mut v[i], &Mat4::from_translation(m), true);
				at += hi - lo + gap;
				n += 1;
			}
			Ok(())
		})?;
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke/Arrange")
	.poll(has_drawing);

	r.add::<Outline, _, _>("stroke.outline", "Outline Strokes", "Turn lines into filled shapes with the form of the line.", |s, a| {
		let n: usize = edit_lists(s, &a.pick, |v, l| {
			let new = l
				.iter()
				.filter(|i| v[**i].stroke)
				.map(|i| {
					let t = settled(&v[*i]);
					let tol = boolean::extent(&t) * 1e-4;
					let mut b = boolean::shape(&boolean::line_area(&t, tol), &t, boolean::height(&t), (t.width * 0.02).max(tol));
					(b.fill, b.stroke, b.fill_color, b.fill_paint, b.dash) = (true, false, t.stroke_color, t.stroke_paint.clone(), Vec::new());
					let mut out = Vec::new();
					if t.fill || a.keep {
						out.push(Stroke { stroke: a.keep, ..one_name(&t) });
					}
					out.push(b);
					(*i, out)
				})
				.collect();
			Ok(replace(v, new))
		})?
		.into_iter()
		.sum();
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);
	r.add::<Boolean, _, _>("stroke.boolean", "Combine Shapes", "Union, difference, intersection or exclusion of closed shapes. Subtract takes the upper ones out of the lowest.", |s, a| {
		let op = Op::of(if a.op.is_empty() { "union" } else { &a.op }).ok_or_else(|| anyhow!("op: '{}' is not one of union, subtract, intersect, exclude", a.op))?;
		let out = edit_lists(s, &a.pick, |v, l| {
			if l.len() < 2 {
				bail!("select at least two shapes");
			}
			let list: Vec<Stroke> = l.iter().map(|i| settled(&v[*i])).collect();
			let size = list.iter().map(boolean::extent).fold(0.0, f32::max);
			let tol = size * 1e-4;
			let mut c = area(&list[0], tol);
			for x in &list[1..] {
				c = boolean::combine(&c, &area(x, tol), op);
			}
			let base = if op == Op::Subtract { &list[0] } else { &list[list.len() - 1] };
			let curved = list.iter().any(|s| !s.handles.is_empty());
			let mut n = boolean::shape(&c, base, boolean::height(&list[0]), if curved { tol * 3.0 } else { 0.0 });
			n.fill |= !n.stroke;
			n.name = list.iter().map(|s| s.name.clone()).find(|n| !n.is_empty()).unwrap_or_default();
			let whole = json!({ "area": round(boolean::total(&c)), "contours": c.len(), "points": n.points.len() });
			if a.keep {
				l.iter().for_each(|i| v[*i].selected = false);
				n.name = if n.name.is_empty() { n.name } else { unique(&n.name, v.iter().map(|s| s.name.as_str())) };
				v.push(Stroke { selected: true, ..n });
			} else {
				let first = if c.is_empty() { Vec::new() } else { vec![n] };
				replace(v, l.iter().enumerate().map(|(k, i)| (*i, if k == 0 { first.clone() } else { Vec::new() })).collect());
			}
			Ok(whole)
		})?;
		Ok(json!({ "shapes": out }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);
	r.add::<Offset, _, _>("stroke.offset", "Offset Path", "Grow or shrink shapes, or move lines sideways.", |s, a| {
		let join = if a.corners.is_empty() { JoinStyle::Round } else { choice("corners", &a.corners)? };
		let n: usize = edit_lists(s, &a.pick, |v, l| {
			let new = l
				.iter()
				.map(|i| {
					let t = settled(&v[*i]);
					let tol = boolean::extent(&t) * 1e-4;
					let mut out = if a.copy { vec![v[*i].clone()] } else { Vec::new() };
					if t.cyclic {
						let c = boolean::offset(&boolean::area_of(&t, tol), a.distance, join, t.miter_limit, tol);
						if !c.is_empty() {
							let fit = if t.handles.is_empty() && join != JoinStyle::Round { 0.0 } else { tol * 5.0 };
							out.push(boolean::shape(&c, &t, boolean::height(&t), fit));
						}
					} else {
						let mut b = t.clone();
						geo::set_paths(&mut b, &geo::paths(&t).iter().map(|q| parallel(q, a.distance, tol)).collect::<Vec<_>>());
						out.push(b);
					}
					if a.copy && out.len() > 1 {
						out[1].name.clear();
					}
					(*i, out)
				})
				.collect();
			Ok(replace(v, new))
		})?
		.into_iter()
		.sum();
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke/Path")
	.drag(Drag::Length("distance"))
	.poll(has_drawing);

	r.add::<Curve, _, _>("stroke.to_bezier", "Convert to Bezier", "Fit Bezier curves through the points.", |s, a| {
		let corner = a.corner.unwrap_or(50.0).to_radians();
		edit_paths(s, &a.pick, |q, t| if !q.curved() { *q = geo::fit_path(q, if a.tolerance > 0.0 { a.tolerance } else { boolean::extent(t) * 1e-3 }, corner) })
	})
	.menu("Stroke/Path")
	.drag(Drag::Length("tolerance"))
	.poll(has_drawing);
	r.add::<Curve, _, _>("stroke.to_polyline", "Convert to Points", "Replace Bezier curves by points close enough to look the same.", |s, a| edit_paths(s, &a.pick, |q, t| *q = q.flat(if a.tolerance > 0.0 { a.tolerance } else { boolean::extent(t) * 1e-3 }))).menu("Stroke/Path").poll(has_drawing);
	r.add::<Handles, _, _>("stroke.set_handles", "Handle Type", "Smooth, sharp or aligned Bezier handles for the selected points, or all.", |s, a| {
		if !matches!(a.kind.as_str(), "" | "auto" | "corner" | "aligned") {
			bail!("kind: '{}' is not one of auto, corner, aligned", a.kind);
		}
		edit_paths(s, &a.pick, |q, _| {
			let some = partial(std::slice::from_ref(q));
			let mut smooth = q.clone();
			smooth.auto_handles();
			for (k, m) in q.knots.iter_mut().zip(smooth.knots).filter(|x| x.0.sel || !some) {
				match a.kind.as_str() {
					"corner" => (k.l, k.r) = (k.p, k.p),
					"aligned" => {
						let d = (k.r - k.l).normalize_or_zero();
						(k.l, k.r) = (k.p - d * k.p.distance(k.l), k.p + d * k.p.distance(k.r));
					}
					_ => (k.l, k.r) = (m.l, m.r),
				}
			}
		})
	})
	.keys(&["drawing:V"])
	.menu("Stroke/Path")
	.poll(has_drawing);
	r.add::<Plain, _, _>("stroke.bake", "Make Plain", "Turn live shapes, text and path operators into points that can be edited one by one.", |s, a| {
		let doc = s.doc.clone();
		let t = now(s);
		let (id, list) = sites(s, &a.pick)?;
		let old = doc.drawings.get(id).unwrap();
		let c = Ctx::new(&doc, old, t);
		let d = s.doc.drawings.get_mut(id).unwrap();
		let mut n = 0;
		for x in list {
			let l = &old.layers[x.layer];
			let bare = DrawingLayer { modifiers: Vec::new(), ..l.clone() };
			let new = x
				.strokes
				.iter()
				.map(|i| {
					let k = &l.frames[x.frame].strokes[*i];
					let v: Vec<Stroke> = eval::pieces_from(&c, &bare, std::slice::from_ref(k)).into_iter().map(eval::plain).enumerate().map(|(j, p)| Stroke { name: if j == 0 { k.name.clone() } else { String::new() }, selected: true, ..p }).collect();
					(*i, v)
				})
				.collect();
			n += replace(&mut d.layers[x.layer].frames[x.frame].strokes, new);
		}
		Ok(json!({ "strokes": n }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);

	r.add::<Plain, _, _>("stroke.copy", "Copy Strokes", "Copy strokes for stroke.paste, also into other frames, layers and drawings.", |s, a| {
		let (id, list) = sites(s, &a.pick)?;
		let d = s.doc.drawings.get(id).unwrap();
		let c = Clip(list.iter().flat_map(|x| x.strokes.iter().map(|i| d.layers[x.layer].frames[x.frame].strokes[*i].clone())).collect());
		let n = c.0.len();
		s.set_ext(c);
		Ok(json!({ "copied": n }))
	})
	.keys(&["drawing:Ctrl+C"])
	.menu("Stroke")
	.poll(has_drawing)
	.no_undo();
	r.add::<Paste, _, _>("stroke.paste", "Paste Strokes", "Put copied strokes into the drawing that shows, or into many at once.", |s, a| {
		let mut c = s.ext::<Clip>().0.clone();
		if c.is_empty() {
			bail!("nothing was copied; use stroke.copy first");
		}
		let m = Mat4::from_translation(a.translate.into());
		c.iter_mut().for_each(|x| { place(x, &m, true); x.selected = true });
		let (_, id) = drawing_of(s, &a.on.object)?;
		let (t, new) = (now(s), auto_key(s));
		let d = s.doc.drawings.get_mut(id).unwrap();
		if d.layers.is_empty() {
			add_layer(d, "Layer");
		}
		let li = writable(d, &a.on.layer)?;
		let l = &mut d.layers[li];
		let frames: Vec<usize> = match a.frames.as_str() {
			"" | "current" => vec![frame_for(l, a.on.frame, t, new)],
			"selected" => (0..l.frames.len()).filter(|i| l.frames[*i].selected).collect(),
			"all" => (0..l.frames.len()).collect(),
			x => bail!("frames: '{x}' is not one of current, selected, all"),
		};
		for fi in &frames {
			let v = &mut l.frames[*fi].strokes;
			v.iter_mut().filter(|s| s.selected).for_each(|s| s.selected = false);
			let mut made = Vec::with_capacity(c.len());
			for x in &c {
				let name = if x.name.is_empty() { String::new() } else { unique(&x.name, v.iter().chain(&made).map(|s: &Stroke| s.name.as_str())) };
				made.push(Stroke { name, ..x.clone() });
			}
			if a.behind {
				v.splice(0..0, made);
			} else {
				v.extend(made);
			}
		}
		Ok(json!({ "strokes": c.len(), "drawings": frames.len(), "layer": l.name }))
	})
	.keys(&["drawing:Ctrl+V"])
	.menu("Stroke")
	.poll(has_drawing);
	r.add::<MoveTo, _, _>("stroke.move_to_layer", "Move to Layer", "Put strokes into another layer at the same frames and the same place.", |s, a| {
		if a.target.is_empty() {
			bail!("name the layer in `target`");
		}
		let (id, list) = sites(s, &a.pick)?;
		let d = s.doc.drawings.get_mut(id).unwrap();
		if d.layer(&a.target).is_none() {
			let old = d.active_layer.clone();
			let i = add_layer(d, &a.target);
			d.active_layer = old;
			// the new layer lies above: numbers of layers above it move
			let moved: Vec<Site> = list.iter().map(|x| Site { layer: x.layer + (x.layer >= i) as usize, ..x.clone() }).collect();
			return carry(s, id, moved, &a.target);
		}
		carry(s, id, list, &a.target)
	})
	.keys(&["drawing:M"])
	.menu("Stroke")
	.poll(has_drawing);

	r.add::<SetPoints, _, _>("stroke.set_points", "Set Points", "Replace the points of a stroke; its look stays.", |s, a| {
		let p = points(&a.points)?;
		for (what, len) in [("pressure", a.pressure.len()), ("handles", a.handles.len())] {
			if len != 0 && len != p.len() {
				bail!("{what}: {len} values for {} points", p.len());
			}
		}
		if p.is_empty() {
			bail!("give at least one point");
		}
		let n = edit(s, &a.pick, |t| {
			settle(t);
			let knots = p.iter().enumerate().map(|(i, p)| Knot { w: a.pressure.get(i).copied().unwrap_or(1.0), l: a.handles.get(i).map_or(*p, |h| Vec3::new(h[0], h[1], p.z)), r: a.handles.get(i).map_or(*p, |h| Vec3::new(h[2], h[3], p.z)), ..Knot::new(*p) }).collect();
			(t.pressure, t.opacity, t.colors) = Default::default();
			geo::set_paths(t, &[Path { knots, closed: a.closed.unwrap_or(t.cyclic) }]);
			Ok(true)
		})?;
		Ok(json!({ "strokes": n }))
	})
	.poll(has_drawing);

	r.add::<Operator, _, _>("stroke.add_operator", "Add Path Operator", "A live operator on single strokes: trim, repeat, round corners, zigzag, wiggle, twist and all other drawing modifiers.", |s, a| {
		let kind = if a.kind.starts_with("draw_") { a.kind.clone() } else { format!("draw_{}", a.kind) };
		let def = defs::def(DefKind::Modifier, &kind).filter(|d| crate::modify::known(&d.id)).ok_or_else(|| anyhow!("no operator '{}'; there are {}", a.kind, crate::modify::definitions().iter().map(|d| d.id.trim_start_matches("draw_").to_string()).collect::<Vec<_>>().join(", ")))?;
		let params = fill(&s.doc, &def, &a.params)?;
		let mut names = Vec::new();
		edit(s, &a.pick, |t| {
			let name = unique(if a.name.is_empty() { &def.label } else { &a.name }, t.modifiers.iter().map(|m| m.name.as_str()));
			t.modifiers.push(Modifier { name: name.clone(), kind: kind.clone(), params: params.clone(), ..Default::default() });
			names.push(name);
			Ok(true)
		})?;
		Ok(json!({ "names": names }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);
	r.add::<RemoveOperator, _, _>("stroke.remove_operator", "Remove Path Operator", "Take live operators off strokes.", |s, a| {
		let mut n = 0;
		edit(s, &a.pick, |t| {
			let before = t.modifiers.len();
			t.modifiers.retain(|m| !a.name.is_empty() && m.name != a.name);
			n += before - t.modifiers.len();
			Ok(true)
		})?;
		Ok(json!({ "removed": n }))
	})
	.menu("Stroke/Path")
	.poll(has_drawing);
}

fn carry(s: &mut Session, id: Id<Drawing>, list: Vec<Site>, target: &str) -> Result<Json> {
	let d = s.doc.drawings.get(id).unwrap();
	let to = writable(d, target)?;
	let c = Ctx::new(&s.doc, d, now(s));
	let home = eval::layer_matrix(&c, &d.layers[to]).inverse();
	let mats: Vec<Mat4> = list.iter().map(|x| home * eval::layer_matrix(&c, &d.layers[x.layer])).collect();
	let d = s.doc.drawings.get_mut(id).unwrap();
	let mut n = 0;
	for (x, m) in list.into_iter().zip(mats) {
		if x.layer == to {
			continue;
		}
		let f = &mut d.layers[x.layer].frames[x.frame];
		let at = f.frame;
		let mut taken = Vec::new();
		for i in x.strokes.iter().rev() {
			let mut t = f.strokes.remove(*i);
			if !m.abs_diff_eq(Mat4::IDENTITY, 1e-6) {
				place(&mut t, &m, true);
			}
			taken.push(t);
		}
		n += taken.len();
		let fi = frame_for(&mut d.layers[to], Some(at), 0.0, false);
		let v = &mut d.layers[to].frames[fi].strokes;
		for mut t in taken.into_iter().rev() {
			if !t.name.is_empty() {
				t.name = unique(&t.name, v.iter().map(|s| s.name.as_str()));
			}
			v.push(t);
		}
	}
	Ok(json!({ "strokes": n, "layer": target }))
}
/// Places given as shares of the length.
fn spots(q: &Path, at: &[f32], tol: f32) -> Vec<Spot> {
	let f = Flat::new(q, tol);
	let len: Vec<f32> = f.p.windows(2).map(|w| w[0].distance(w[1])).collect();
	let total: f32 = len.iter().sum();
	at.iter()
		.filter_map(|t| {
			let mut left = t.clamp(0.0, 1.0) * total;
			for (i, l) in len.iter().enumerate() {
				if left <= *l && *l > 0.0 {
					return Some(f.spot(i, left / l));
				}
				left -= l;
			}
			None
		})
		.collect()
}
/// A big area on the left of a cutting line whose ends go on straight.
fn one_side(line: &[Vec2], all: &[Vec<Vec2>]) -> boolean::Contours {
	let (lo, hi) = all.iter().flatten().chain(line).fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
	let far = (hi - lo).length() * 2.0 + 1.0;
	let n = line.len();
	let (a, b) = ((line[0] - line[1]).normalize_or(Vec2::NEG_X), (line[n - 1] - line[n - 2]).normalize_or(Vec2::X));
	let mut c = vec![line[0] + a * far];
	c.extend_from_slice(line);
	let (first, last) = (c[0], line[n - 1] + b * far);
	c.push(last);
	// round behind the area on the left hand
	let side = (last - first).normalize_or(Vec2::X).perp() * far * 2.0;
	c.push(last + side);
	c.push(first + side);
	boolean::clean(&[c], FillRule::NonZero)
}
/// Outer contours, each with its holes.
fn islands(c: &[Vec<Vec2>]) -> Vec<boolean::Contours> {
	let (outer, holes): (Vec<_>, Vec<_>) = c.iter().cloned().partition(|c| geo::area(c) > 0.0);
	let mut out: Vec<boolean::Contours> = outer.into_iter().map(|c| vec![c]).collect();
	for h in holes {
		if let Some(o) = out.iter_mut().find(|o| geo::winding(&o[0], h[0]) != 0) {
			o.push(h);
		}
	}
	out
}
