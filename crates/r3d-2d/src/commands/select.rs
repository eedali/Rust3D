//! Selecting strokes and points: by place, look or layer.
use super::*;
use crate::cuts::Flat;
use crate::geo;
use rustc_hash::FxHashSet;
use serde_json::json;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Select {
	#[serde(flatten)]
	on: On,
	/// all, none, invert, box, lasso, circle, color, similar, name, layer, more, less, ends, linked, random
	how: String,
	/// set, add, remove, toggle
	action: String,
	/// Select single points instead of whole strokes
	points: bool,
	/// box: two corners [[x, y], [x, y]]; lasso: outline; circle: the middle
	shape: Vec<[f32; 2]>,
	/// circle: radius; random: seed
	radius: f32,
	/// color: colour to look for; similar uses that of the selected strokes
	color: Option<Color>,
	/// color and similar: allowed difference; random: share
	tolerance: Option<f32>,
	/// name: strokes by number or name, * and ? stand for anything
	strokes: Vec<Which>,
	/// Also strokes in other layers that show; default for box, lasso, circle, all, none
	all_layers: Option<bool>,
	/// Deselect everything in the layers that are not looked at
	alone: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct At {
	#[serde(flatten)]
	on: On,
	/// Point to look at
	at: [f32; 2],
	/// How far a line may be away
	radius: Option<f32>,
	/// Select what is found
	select: Option<bool>,
	/// Add to the selection, or take out of it
	toggle: bool,
	/// Only the point next to `at`
	points: bool,
}

/// A stroke hit by a click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
	pub layer: usize,
	pub frame: usize,
	pub stroke: usize,
	/// nearest point, for plain strokes
	pub point: usize,
	pub distance: f32,
}
/// The front-most stroke within `radius` of a place of the drawing: lines first, then fills.
pub fn pick(doc: &Document, id: Id<Drawing>, time: f64, at: Vec2, radius: f32) -> Option<Hit> {
	pick_in(&Ctx::new(doc, doc.drawings.get(id)?, time), at, radius)
}
/// The same with what `c` knows of the scene: bent drawings and labels are found where they are seen.
pub fn pick_in(c: &Ctx, at: Vec2, radius: f32) -> Option<Hit> {
	let d = c.drawing;
	let list: Vec<(usize, usize, eval::Sheet)> = (0..d.layers.len())
		.rev()
		.filter(|i| !d.layers[*i].group && !d.layers[*i].locked && eval::shows(d, &d.layers[*i]))
		.filter_map(|i| Some((i, eval::drawing_at(&d.layers[i], c.time)?.0, eval::sheet(c, i))))
		.collect();
	for want_fill in [false, true] {
		for (li, frame, sheet) in &list {
			let m = sheet.m.inverse();
			let (p, k) = (m.transform_point3(at.extend(0.0)).truncate(), geo::plane_scale(&m));
			let v = &d.layers[*li].frames[*frame].strokes;
			let mut seen = None;
			for x in sheet.pieces.iter().rev() {
				let i = x.from as usize;
				let Some(own) = v.get(i) else { continue };
				let s = eval::plain(x.clone());
				let mut hit = None;
				if let Some((a, b)) = geo::bounds(&s) {
					let r = radius * k + if s.stroke { s.width * 0.5 } else { 0.0 };
					if p.cmpge(a.truncate() - r).all() && p.cmple(b.truncate() + r).all() {
						let tol = crate::boolean::extent(&s) * 1e-3;
						hit = if want_fill {
							let polys: Vec<Vec<Vec2>> = geo::lines(&s, tol).iter().map(|l| l.p.iter().map(|p| p.truncate()).collect()).collect();
							(s.fill && geo::inside(&s, &polys, p)).then_some(0.0)
						} else {
							(s.stroke || !s.fill).then(|| geo::paths(&s).iter().filter_map(|q| Flat::new(q, tol).nearest(p)).map(|x| x.0).min_by(f32::total_cmp).filter(|d| *d <= r)).flatten()
						};
					}
				}
				// between the letters is still on the text
				if want_fill && hit.is_none() && own.kind == "text" && seen != Some(i) {
					let (lo, hi) = crate::text::measure(c.doc, &own.params, c.time, c.fps());
					let q = eval::placement(own).inverse().transform_point3(p.extend(0.0)).truncate();
					hit = (q.cmpge(lo).all() && q.cmple(hi).all()).then_some(0.0);
				}
				seen = Some(i);
				if let Some(distance) = hit {
					let q = eval::placement(own).inverse().transform_point3(p.extend(0.0)).truncate();
					let point = own.points.iter().enumerate().min_by(|a, b| a.1.truncate().distance(q).total_cmp(&b.1.truncate().distance(q))).map_or(0, |x| x.0);
					return Some(Hit { layer: *li, frame: *frame, stroke: i, point, distance: distance / k.max(1e-9) });
				}
			}
		}
	}
	None
}

fn near(a: Vec4, b: Vec4) -> f32 {
	use crate::raster::ink::to_oklab;
	to_oklab(a.truncate()).distance(to_oklab(b.truncate())) + (a.w - b.w).abs() * 0.5
}
fn look(s: &Stroke) -> Vec4 {
	if s.stroke { s.stroke_color } else { s.fill_color }
}

pub fn register(r: &mut Registry) {
	r.add::<Select, _, _>("stroke.select", "Select Strokes", "Select strokes or points: all, by a box, a lasso or a circle, by colour, name or layer.", |s, a| {
		let (_, id) = drawing_of(s, &a.on.object)?;
		let t = now(s);
		let d = s.doc.drawings.get(id).unwrap();
		let how = if a.how.is_empty() { if a.shape.len() > 2 { "lasso" } else if a.shape.len() == 2 { "box" } else if !a.strokes.is_empty() { "name" } else { "all" } } else { a.how.as_str() };
		let wide = a.all_layers.unwrap_or(a.on.layer.is_empty() && matches!(how, "box" | "lasso" | "circle" | "all" | "none" | "invert" | "more" | "less" | "ends" | "linked"));
		let layers: Vec<usize> = if wide { (0..d.layers.len()).filter(|i| !d.layers[*i].group && !d.layers[*i].locked && eval::shows(d, &d.layers[*i])).collect() } else { vec![writable(d, &a.on.layer)?] };
		let ring: Vec<Vec2> = a.shape.iter().map(|p| Vec2::from(*p)).collect();
		match how {
			"box" if ring.len() != 2 => bail!("a box needs two corners in `shape`"),
			"lasso" if ring.len() < 3 => bail!("a lasso needs at least three points in `shape`"),
			"circle" if ring.len() != 1 || a.radius <= 0.0 => bail!("a circle needs its middle in `shape` and a radius"),
			_ => {}
		}
		let c = Ctx::new(&s.doc, d, t);
		let wanted = match how {
			"color" => vec![a.color.as_ref().ok_or_else(|| anyhow!("give the color to look for"))?.need()?],
			"similar" => {
				let v: Vec<Vec4> = layers.iter().filter_map(|li| frame_of(&d.layers[*li], a.on.frame, t).map(|f| &d.layers[*li].frames[f])).flat_map(|f| f.strokes.iter().filter(|s| s.selected).map(look)).collect();
				if v.is_empty() {
					bail!("select a stroke with the look you want first");
				}
				v
			}
			_ => Vec::new(),
		};
		let tol = a.tolerance.unwrap_or(if how == "random" { 0.5 } else { 0.05 });
		let action = if a.action.is_empty() { if matches!(how, "invert" | "more" | "less" | "none" | "linked") { "own" } else { "set" } } else { a.action.as_str() };
		if !matches!(action, "own" | "set" | "add" | "remove" | "toggle") {
			bail!("action: '{action}' is not one of set, add, remove, toggle");
		}
		let mats: Vec<Mat4> = layers.iter().map(|li| eval::layer_matrix(&c, &d.layers[*li])).collect();
		let hits = |p: Vec2| match how {
			"box" => p.cmpge(ring[0].min(ring[1])).all() && p.cmple(ring[0].max(ring[1])).all(),
			"lasso" => geo::winding(&ring, p) != 0,
			"circle" => p.distance(ring[0]) <= a.radius,
			_ => true,
		};
		let (mut n, mut pts) = (0, 0);
		let d = s.doc.drawings.get_mut(id).unwrap();
		if a.alone {
			for (i, l) in d.layers.iter_mut().enumerate().filter(|x| !layers.contains(&x.0)) {
				let Some(f) = frame_of(l, a.on.frame, t).filter(|f| l.frames[*f].strokes.iter().any(|s| s.selected)) else { continue };
				debug_assert!(!layers.contains(&i));
				l.frames[f].strokes.iter_mut().for_each(|s| (s.selected, s.point_selected) = (false, Default::default()));
			}
		}
		for (li, m) in layers.into_iter().zip(mats) {
			let Some(fi) = frame_of(&d.layers[li], a.on.frame, t) else { continue };
			let named: FxHashSet<usize> = if how == "name" { let v = &d.layers[li].frames[fi].strokes; a.strokes.iter().flat_map(|w| match w { Which::Number(i) => vec![*i], Which::Name(n) => (0..v.len()).filter(|i| wild(n, &v[*i].name)).collect() }).collect() } else { Default::default() };
			for (i, s) in d.layers[li].frames[fi].strokes.iter_mut().enumerate() {
				let count = s.points.len();
				let on = |v: bool, hit: bool| match action {
					"add" => v || hit,
					"remove" => v && !hit,
					"toggle" => v != hit,
					_ => hit,
				};
				if a.points || matches!(how, "more" | "less" | "ends" | "linked") {
					let was: Vec<bool> = (0..count).map(|i| s.point_selected.get(i).map_or(s.selected && s.point_selected.is_empty(), |x| *x != 0)).collect();
					let m = m * eval::placement(s);
					let runs: Vec<_> = geo::contours(s).collect();
					let side = |i: usize, back: bool| {
						let r = runs.iter().find(|r| r.contains(&i)).unwrap();
						if back { if i > r.start { i - 1 } else if s.cyclic { r.end - 1 } else { i } } else if i + 1 < r.end { i + 1 } else if s.cyclic { r.start } else { i }
					};
					let now: Vec<bool> = (0..count)
						.map(|i| match how {
							"none" => false,
							"invert" => !was[i],
							"more" => was[i] || was[side(i, true)] || was[side(i, false)],
							"less" => was[i] && was[side(i, true)] && was[side(i, false)],
							"linked" => was.iter().any(|x| *x),
							"ends" => on(was[i], !s.cyclic && runs.iter().any(|r| r.start == i || r.end == i + 1)),
							"random" => on(was[i], geo::rand(i as u32, a.radius as u32) < tol),
							_ => on(was[i], hits(m.transform_point3(s.points[i]).truncate())),
						})
						.collect();
					s.selected = now.iter().any(|x| *x);
					s.point_selected = if s.selected { now.iter().map(|x| *x as u8).collect() } else { Default::default() };
					pts += now.iter().filter(|x| **x).count();
				} else {
					let hit = match how {
						"all" | "layer" => true,
						"none" => false,
						"invert" => !s.selected,
						"name" => named.contains(&i),
						"color" | "similar" => wanted.iter().any(|w| near(*w, look(s)) <= tol),
						"random" => geo::rand(i as u32, a.radius as u32) < tol,
						"box" | "lasso" | "circle" => {
							// a stroke counts when any of it lies inside, also between its points
							let t = settled(s);
							let mut on = false;
							geo::each_line(&t, crate::boolean::extent(&t) * 2e-3, &mut |l| {
								for i in 0..l.segs().max(1) {
									let (p, q) = (m.transform_point3(l.p[i]).truncate(), m.transform_point3(l.p[(i + 1) % l.p.len()]).truncate());
									on |= hits(p) || hits(q);
									if !on {
										on = match how {
											"circle" => geo::seg_dist(ring[0], p, q).0 <= a.radius,
											_ => {
												let (lo, hi) = (ring[0].min(ring[1]), ring[0].max(ring[1]));
												let edge = if how == "box" { vec![lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)] } else { ring.clone() };
												(0..edge.len()).any(|k| geo::cross(p, q, edge[k], edge[(k + 1) % edge.len()]).is_some())
											}
										};
									}
								}
							});
							on
						}
						h => bail!("how: '{h}' is not one of all, none, invert, box, lasso, circle, color, similar, name, layer, more, less, ends, linked, random"),
					};
					s.selected = on(s.selected, hit);
					s.point_selected = Default::default();
				}
				n += s.selected as usize;
			}
		}
		Ok(json!({ "strokes": n, "points": pts }))
	})
	.keys(&["drawing:A", "drawing:B"])
	.menu("Stroke/Select")
	.poll(has_drawing);

	r.add::<At, _, _>("stroke.pick", "Pick Stroke", "Find (and select) the stroke at a point: what a click does.", |s, a| {
		let (o, id) = drawing_of(s, &a.on.object)?;
		let hit = {
			let (world, t) = (r3d_eval::World::new(&s.doc), now(s));
			let d = s.doc.drawings.get(id).unwrap();
			let view = sight(&s.doc, &world, d, t);
			let c = Ctx { object: o, world: Some(&world), view: view.as_ref(), ..Ctx::new(&s.doc, d, t) };
			pick_in(&c, a.at.into(), a.radius.unwrap_or(0.02 * shape::unit(s, &a.on)).max(0.0))
		};
		let d = s.doc.drawings.get_mut(id).unwrap();
		if let Some(h) = hit.filter(|_| a.select.unwrap_or(true) && !a.toggle) {
			d.active_layer = d.layers[h.layer].name.clone();
		}
		if a.select.unwrap_or(true) {
			for (li, l) in d.layers.iter_mut().enumerate() {
				for (fi, f) in l.frames.iter_mut().enumerate() {
					if !a.toggle && f.strokes.iter().any(|s| s.selected) {
						f.strokes.iter_mut().for_each(|s| (s.selected, s.point_selected) = (false, Default::default()));
					}
					if let Some(h) = hit.filter(|h| (h.layer, h.frame) == (li, fi)) {
						let s = &mut f.strokes[h.stroke];
						if a.points && s.kind.is_empty() {
							let mut v: Vec<u8> = if s.point_selected.len() == s.points.len() { s.point_selected.to_vec() } else { vec![0; s.points.len()] };
							v[h.point] = !(a.toggle && v[h.point] != 0) as u8;
							s.selected = v.iter().any(|x| *x != 0);
							s.point_selected = v.into();
						} else {
							s.selected = !(a.toggle && s.selected);
						}
					}
				}
			}
		}
		Ok(match hit {
			None => Json::Null,
			Some(h) => {
				let l = &d.layers[h.layer];
				let s = &l.frames[h.frame].strokes[h.stroke];
				json!({ "layer": l.name, "frame": l.frames[h.frame].frame, "index": h.stroke, "name": s.name, "shape": s.kind, "point": h.point, "distance": round(h.distance) })
			}
		})
	})
	.poll(has_drawing);
}
