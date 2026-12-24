//! drawing.erase: the eraser, whole strokes, exact pieces or softly.
use super::stroke::replace;
use super::*;
use crate::boolean::{self, Op};
use crate::cuts;
use crate::geo::{self, Path};
use serde_json::json;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Erase {
	#[serde(flatten)]
	on: On,
	/// Way of the eraser: one or more points, in the layer; with all_layers in the drawing
	path: Vec<[f32; 2]>,
	/// Half the size of the eraser
	radius: Option<f32>,
	/// point (exactly what it covers), stroke (everything it touches), soft (fades lines)
	mode: String,
	/// soft: how much one pass takes away
	strength: Option<f32>,
	/// Erase in all layers that show and are not locked
	all_layers: bool,
	/// Drawings to erase in: current, selected, all
	frames: String,
	/// Leave fills alone
	lines_only: bool,
}

fn soften(q: &Path, line: &[Vec2], r: f32, k: f32) -> Option<Vec<Path>> {
	let near = |p: Vec3| {
		let d = cuts::away(line, p.truncate()) / r;
		if d < 1.0 { (1.0 - d * d).powi(2) } else { 0.0 }
	};
	let mut w = q.clone();
	// enough points for a smooth transition
	let mut i = 0;
	let mut hit = q.knots.iter().any(|k| near(k.p) > 0.0);
	while i < w.segs() && w.knots.len() < 200_000 {
		let (a, b) = w.seg(i);
		let len = a.p.distance(b.p);
		let mid = cuts::point(&w, (i, 0.5));
		if len > r * 0.25 && cuts::away(line, mid.truncate()) < r + len {
			w.insert(i, 0.5);
			hit |= near(mid) > 0.0;
			continue;
		}
		i += 1;
	}
	if !hit {
		return None;
	}
	for x in &mut w.knots {
		x.a *= 1.0 - k * near(x.p);
	}
	// what has become invisible goes away
	let n = w.knots.len();
	let gone: Vec<bool> = w.knots.iter().map(|k| k.a < 0.02).collect();
	if gone.iter().all(|x| *x) {
		return Some(Vec::new());
	}
	if !gone.iter().any(|x| *x) {
		return Some(vec![w]);
	}
	let start = if w.closed { gone.iter().position(|x| *x).unwrap() } else { 0 };
	let mut out = vec![Vec::new()];
	for j in 0..n {
		let i = (start + j) % n;
		if gone[i] {
			out.push(Vec::new());
		} else {
			out.last_mut().unwrap().push(w.knots[i].clone());
		}
	}
	Some(out.into_iter().filter(|k| k.len() > 1).map(|knots| Path { knots, closed: false }).collect())
}

/// What is left of a stroke; None = untouched.
fn wipe(s: &Stroke, line: &[Vec2], r: f32, mode: &str, k: f32, lines_only: bool, rubber: &boolean::Contours) -> Option<Vec<Stroke>> {
	let t = settled(s);
	let (a, b) = geo::bounds(&t)?;
	let w = if t.stroke { t.width * 0.5 } else { 0.0 };
	let (lo, hi) = line.iter().fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
	if a.truncate().cmpgt(hi + r + w).any() || b.truncate().cmplt(lo - r - w).any() {
		return None;
	}
	let tol = boolean::extent(&t) * 2e-4;
	let paths = geo::paths(&t);
	let filled = t.fill && !lines_only;
	if mode == "stroke" {
		let touched = (t.stroke && paths.iter().any(|q| cuts::erase(q, line, r + w, tol).is_some())) || (filled && boolean::total(&boolean::combine(&boolean::area_of(&t, tol), rubber, Op::Intersect)).abs() > 0.0);
		return touched.then(Vec::new);
	}
	let mut out = Vec::new();
	let mut changed = false;
	if filled {
		let all = boolean::area_of(&t, tol);
		let left = boolean::combine(&all, rubber, Op::Subtract);
		let (x, y) = (boolean::total(&all), boolean::total(&left));
		if (x - y).abs() > x.abs() * 1e-6 {
			changed = true;
			if !left.is_empty() {
				out.push(Stroke { stroke: false, ..boolean::shape(&left, &t, boolean::height(&t), if t.handles.is_empty() { tol * 2.0 } else { tol * 5.0 }) });
			}
		}
	}
	if t.stroke {
		let mut left: Vec<Path> = Vec::new();
		let mut hit = false;
		for q in paths {
			match if mode == "soft" { soften(&q, line, r, k) } else { cuts::erase(&q, line, r, tol) } {
				Some(v) => {
					hit = true;
					left.extend(v);
				}
				None => left.push(q),
			}
		}
		if hit || changed {
			if t.fill && !changed {
				// the line was touched but not the fill below it
				out.push(Stroke { stroke: false, ..t.clone() });
			}
			for q in left {
				let mut n = Stroke { fill: false, ..t.clone() };
				geo::set_paths(&mut n, std::slice::from_ref(&q));
				n.cyclic = q.closed;
				out.push(n);
			}
			changed = true;
		}
	}
	for x in out.iter_mut().skip(1) {
		x.name.clear();
	}
	changed.then_some(out)
}

pub fn register(r: &mut Registry) {
	r.add::<Erase, _, _>("drawing.erase", "Erase", "Rub out along a way: exactly what the eraser covers, whole strokes, or softly.", |s, a| {
		let line: Vec<Vec2> = a.path.iter().map(|p| Vec2::from(*p)).filter(|p| p.is_finite()).collect();
		if line.is_empty() {
			bail!("give the way of the eraser in `path`");
		}
		let mode = if a.mode.is_empty() { "point" } else { a.mode.as_str() };
		if !matches!(mode, "point" | "stroke" | "soft") {
			bail!("mode: '{mode}' is not one of point, stroke, soft");
		}
		let r = a.radius.unwrap_or(0.05).max(1e-6);
		let (_, id) = drawing_of(s, &a.on.object)?;
		let t = now(s);
		let d = s.doc.drawings.get(id).unwrap();
		let layers: Vec<usize> = if a.all_layers { (0..d.layers.len()).filter(|i| !d.layers[*i].group && !d.layers[*i].locked && eval::shows(d, &d.layers[*i])).collect() } else { vec![writable(d, &a.on.layer)?] };
		// layers that have moved see the way elsewhere
		let ways: Vec<(usize, Vec<Vec2>, f32, boolean::Contours)> = {
			let world = r3d_eval::World::new(&s.doc);
			let c = eval::Ctx { world: Some(&world), ..eval::Ctx::new(&s.doc, d, t) };
			layers
				.iter()
				.map(|li| {
					let m = if a.all_layers { eval::layer_matrix(&c, &d.layers[*li]).inverse() } else { Mat4::IDENTITY };
					let line: Vec<Vec2> = line.iter().map(|p| m.transform_point3(p.extend(0.0)).truncate()).collect();
					let r = r * geo::plane_scale(&m);
					let rub = Stroke { points: line.iter().map(|p| p.extend(0.0)).collect(), width: r * 2.0, ..Default::default() };
					let rubber = boolean::line_area(&rub, r * 1e-2);
					(*li, line, r, rubber)
				})
				.filter(|w| w.2.is_finite() && w.1.iter().all(|p| p.is_finite()))
				.collect()
		};
		let (mut hit, mut left) = (0, 0);
		let d = s.doc.drawings.get_mut(id).unwrap();
		for (li, line, r, rubber) in ways {
			let l = &mut d.layers[li];
			let frames: Vec<usize> = match a.frames.as_str() {
				"" | "current" => frame_of(l, a.on.frame, t).into_iter().collect(),
				"selected" => (0..l.frames.len()).filter(|i| l.frames[*i].selected).collect(),
				"all" => (0..l.frames.len()).collect(),
				x => bail!("frames: '{x}' is not one of current, selected, all"),
			};
			for fi in frames {
				use rayon::prelude::*;
				let new: Vec<(usize, Vec<Stroke>)> = l.frames[fi].strokes.par_iter().enumerate().filter(|(_, s)| s.visible).filter_map(|(i, s)| wipe(s, &line, r, mode, a.strength.unwrap_or(0.5).clamp(0.0, 1.0), a.lines_only, &rubber).map(|v| (i, v))).collect();
				if !new.is_empty() {
					hit += new.len();
					left += replace(&mut l.frames[fi].strokes, new);
				}
			}
		}
		Ok(json!({ "touched": hit, "left": left }))
	})
	.menu("Stroke")
	.poll(has_drawing);
}
