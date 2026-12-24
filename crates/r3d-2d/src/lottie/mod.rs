//! Lottie export: whatever the drawing does, modifiers and callouts included, is looked at frame by frame and written
//! as keyed shapes. Where the shapes themselves change, as in hand-drawn animation, a new Lottie layer takes over.
//! Format: https://lottiefiles.github.io/lottie-docs/
pub mod import;

use crate::eval::{self, Ctx, Piece};
use crate::geo::{self, Path};
use crate::raster::ink::{self, Tone, srgb};
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::*;
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct Export {
	pub start: f64,
	pub end: f64,
	/// pixels per unit; None = 1 on drawings measured in pixels, else 100
	pub scale: Option<f32>,
	/// size of the picture in units, its middle at 0, 0; None = the canvas, or the box round all artwork
	pub size: Option<Vec2>,
	pub object: Id<Object>,
	/// picture shape for callouts: width / height
	pub camera: Option<f32>,
}

/// Something with one colour or gradient; all numbers that can change with time are in `ch`.
#[derive(Clone, PartialEq, Debug)]
struct Elem {
	line: bool,
	cap: i32,
	join: i32,
	rule: i32,
	trim: bool,
	/// 0 = plain colour, 1 = linear, 2 = radial
	paint: i32,
	stops: usize,
	closed: Vec<bool>,
	name: String,
	ch: Vec<Vec<f32>>,
}
impl Elem {
	fn like(&self, o: &Elem) -> bool {
		let k = |e: &Elem| (e.line, e.cap, e.join, e.rule, e.paint, e.stops);
		k(self) == k(o) && self.closed == o.closed && self.ch.len() == o.ch.len() && self.ch.iter().zip(&o.ch).all(|(a, b)| a.len() == b.len())
	}
}
struct Shown {
	opacity: f32,
	elems: Vec<Elem>,
	matte: Option<(i32, Vec<Elem>)>,
}

pub fn export(doc: &Document, id: Id<Drawing>, o: &Export) -> Option<(Json, Vec<String>)> {
	let d = doc.drawings.get(id)?;
	let plan = r3d_anim::Plan::new(doc);
	let n = ((o.end - o.start).max(0.0).floor() as usize + 1).min(20_000);
	let at = |i: usize| {
		let mut x = doc.clone();
		plan.apply(&mut x, o.start + i as f64);
		x
	};
	let k = o.scale.filter(|k| *k > 0.0).unwrap_or(if d.screen_space { 1.0 } else { 100.0 });
	let (lo, hi) = match o.size.or(d.screen_space.then_some(d.canvas)) {
		Some(s) => (-s * 0.5, s * 0.5),
		None => (0..n)
			.into_par_iter()
			.step_by(n.div_ceil(60))
			.filter_map(|i| {
				let x = at(i);
				let world = r3d_eval::World::new(&x);
				crate::paint::bounds(&Ctx { object: o.object, world: Some(&world), ..Ctx::new(&x, x.drawings.get(id)?, o.start + i as f64) })
			})
			.map(|b| (b.0.truncate(), b.1.truncate()))
			.reduce_with(|a, b| (a.0.min(b.0), a.1.max(b.1)))
			.unwrap_or((-Vec2::ONE, Vec2::ONE)),
	};
	let f = Mat4::from_scale(Vec3::new(k, -k, 1.0)) * Mat4::from_translation(Vec3::new(-lo.x, -hi.y, 0.0));
	let frames: Vec<(Vec<Option<Shown>>, BTreeSet<String>)> = (0..n)
		.into_par_iter()
		.map(|i| {
			let x = at(i);
			let t = o.start + i as f64;
			let world = r3d_eval::World::new(&x);
			let d = x.drawings.get(id).unwrap();
			let view = o.camera.and_then(|a| {
				let h = d.canvas.y.max(1.0);
				r3d_eval::lens(&x, &world, r3d_eval::camera_at(&x, t), a).map(|l| crate::raster::View::of(&l, (h * a).round() as usize, h as usize))
			});
			let c = Ctx { object: o.object, world: Some(&world), view: view.as_ref(), ..Ctx::new(&x, d, t) };
			let mut lost = BTreeSet::new();
			(order(d).into_iter().map(|j| shown(&c, j, &f, &mut lost)).collect(), lost)
		})
		.collect();
	let mut lost: BTreeSet<String> = frames.iter().flat_map(|f| f.1.iter().cloned()).collect();
	let mut layers = Vec::new();
	for (j, li) in order(d).into_iter().enumerate() {
		let l = &d.layers[li];
		if !l.effects.is_empty() {
			lost.insert("layer effects".into());
		}
		let mut a = 0;
		while a < n {
			let Some(first) = &frames[a].0[j] else {
				a += 1;
				continue;
			};
			let same = |s: &Shown| s.elems.len() == first.elems.len() && s.elems.iter().zip(&first.elems).all(|(a, b)| a.like(b)) && match (&s.matte, &first.matte) {
				(None, None) => true,
				(Some(a), Some(b)) => a.0 == b.0 && a.1.len() == b.1.len() && a.1.iter().zip(&b.1).all(|(a, b)| a.like(b)),
				_ => false,
			};
			let mut b = a + 1;
			while b < n && frames[b].0[j].as_ref().is_some_and(same) {
				b += 1;
			}
			let run: Vec<&Shown> = (a..b).map(|i| frames[i].0[j].as_ref().unwrap()).collect();
			let shapes = |of: &dyn Fn(&Shown) -> &Vec<Elem>| -> Vec<Json> { (0..of(first).len()).rev().map(|e| element(&run.iter().map(|s| &of(s)[e]).collect::<Vec<_>>(), a)).collect() };
			let opacity = keys(&run.iter().map(|s| vec![s.opacity * 100.0]).collect::<Vec<_>>(), a, 0.1, &|v| json!(v));
			let still = |v: Json| json!({ "a": 0, "k": v });
			let make = |name: &str, o: Json, shapes: Vec<Json>| json!({
				"ddd": 0, "ty": 4, "nm": name, "sr": 1, "ao": 0, "ip": a, "op": b, "st": 0, "bm": mode(l.blend),
				"ks": { "o": o, "r": still(json!(0)), "p": still(json!([0, 0, 0])), "a": still(json!([0, 0, 0])), "s": still(json!([100, 100, 100])) },
				"shapes": shapes,
			});
			let mut own = make(&l.name, opacity, shapes(&|s| &s.elems));
			if let Some((how, _)) = &first.matte {
				own["tt"] = json!(how);
			}
			layers.push(own);
			if first.matte.is_some() {
				let mut m = make(&format!("{} mask", l.name), still(json!(100)), shapes(&|s| &s.matte.as_ref().unwrap().1));
				m["td"] = json!(1);
				m["bm"] = json!(0);
				layers.push(m);
			}
			a = b;
		}
	}
	// the top layer comes first
	layers.reverse();
	for (i, l) in layers.iter_mut().enumerate() {
		l["ind"] = json!(i + 1);
	}
	let size = ((hi - lo) * k).round();
	let j = json!({ "v": "5.7.0", "fr": doc.active_scene().fps, "ip": 0, "op": n, "w": size.x as i64, "h": size.y as i64, "nm": d.name, "ddd": 0, "assets": [], "layers": layers });
	Some((j, lost.into_iter().collect()))
}

/// Layers from back to front the way groups nest them.
fn order(d: &Drawing) -> Vec<usize> {
	fn walk(d: &Drawing, up: Option<&str>, depth: u32, out: &mut Vec<usize>) {
		for (i, l) in d.layers.iter().enumerate() {
			let here = match up {
				Some(n) => l.parent == n,
				None => l.parent.is_empty() || d.layer(&l.parent).is_none(),
			};
			if here && depth < 32 {
				if l.group { walk(d, Some(&l.name), depth + 1, out) } else { out.push(i) }
			}
		}
	}
	let mut out = Vec::new();
	walk(d, None, 0, &mut out);
	out
}
fn mode(b: BlendMode) -> i32 {
	use BlendMode::*;
	match b {
		Normal | Subtract => 0,
		Multiply => 1,
		Screen => 2,
		Overlay => 3,
		Darken => 4,
		Lighten => 5,
		ColorDodge => 6,
		ColorBurn => 7,
		HardLight => 8,
		SoftLight => 9,
		Difference => 10,
		Exclusion => 11,
		Hue => 12,
		Saturation => 13,
		Color => 14,
		Luminosity => 15,
		Add => 16,
	}
}
fn shown(c: &Ctx, i: usize, f: &Mat4, lost: &mut BTreeSet<String>) -> Option<Shown> {
	let d = c.drawing;
	let l = &d.layers[i];
	if l.mask_only || !eval::shows(d, l) {
		return None;
	}
	let (mut opacity, mut tone, mut mask) = (1.0, Tone::default(), None);
	let mut up = Some(l);
	let mut groups = Vec::new();
	while let Some(x) = up.filter(|_| groups.len() < 32) {
		if x.mask_only {
			return None;
		}
		opacity *= x.opacity.clamp(0.0, 1.0);
		if tone.factor == 0.0 {
			tone = Tone { tint: x.tint, factor: x.tint_factor.clamp(0.0, 1.0), ..tone };
		}
		if !x.masks.is_empty() && mask.replace(x).is_some() || x.masks.len() > 1 {
			lost.insert("more than one mask on a layer".into());
		}
		groups.push(&x.name);
		up = if x.parent.is_empty() { None } else { d.layer(&x.parent) };
	}
	let elems = elements(c, i, f, &tone, lost);
	if elems.is_empty() || opacity <= 0.0 {
		return None;
	}
	let matte = mask.map(|m| {
		let how = 1 + m.invert_mask as i32 + 2 * m.mask_luma as i32;
		let mut v = Vec::new();
		if let Some(j) = m.masks.first().and_then(|n| d.layer_index(n)) {
			for x in order(d) {
				let mut at = Some(&d.layers[x]);
				let mut n = 0;
				while let Some(y) = at.filter(|_| n < 32) {
					if y.name == d.layers[j].name {
						v.extend(elements(c, x, f, &Tone::default(), lost));
						break;
					}
					at = if y.parent.is_empty() { None } else { d.layer(&y.parent) };
					n += 1;
				}
			}
		}
		(how, v)
	});
	Some(Shown { opacity, elems, matte })
}
fn elements(c: &Ctx, i: usize, f: &Mat4, tone: &Tone, lost: &mut BTreeSet<String>) -> Vec<Elem> {
	let s = eval::sheet(c, i);
	let m = *f * s.m;
	let mut out = Vec::new();
	for p in &s.pieces {
		piece(p, &m, tone, lost, &mut out);
	}
	out
}
fn curves(p: &[Path]) -> (Vec<bool>, Vec<Vec<f32>>) {
	p.iter()
		.filter(|p| p.knots.len() > 1)
		.map(|p| (p.closed, p.knots.iter().flat_map(|k| { let (l, r) = (k.l - k.p, k.r - k.p); [k.p.x, k.p.y, l.x, l.y, r.x, r.y] }).collect()))
		.unzip()
}
fn piece(p: &Piece, m: &Mat4, tone: &Tone, lost: &mut BTreeSet<String>, out: &mut Vec<Elem>) {
	let mut s = p.s.clone();
	eval::transform(&mut s, &(*m * p.m));
	let a = s.alpha.clamp(0.0, 1.0) * 100.0;
	if p.blur > 0.0 || (s.stroke && s.hardness < 0.999) {
		lost.insert("soft edges".into());
	}
	let mean = |v: &[f32]| if v.is_empty() { 1.0 } else { v.iter().sum::<f32>() / v.len() as f32 };
	let mut paint = |q: &Paint, c: Vec4| -> (i32, usize, Vec<Vec<f32>>) {
		let flat = |c: Vec4| { let c = tone.apply(c); let v = if c.w > 0.0 { c.xyz() / c.w } else { Vec3::ZERO }; (v.to_array().map(|x| srgb(x.clamp(0.0, 1.0))), c.w) };
		let kind = match q.kind {
			PaintKind::Linear if !q.stops.is_empty() => 1,
			PaintKind::Radial if !q.stops.is_empty() => 2,
			PaintKind::Solid => 0,
			_ => {
				lost.insert("pictures and conic gradients".into());
				0
			}
		};
		if kind == 0 {
			let (v, w) = flat(c);
			return (0, 0, vec![v.to_vec(), vec![w * 100.0]]);
		}
		// colours in between are mixed as sRGB numbers there
		let ramp = ink::ramp(&q.stops, q.mix, &Tone::default());
		let n = if q.mix == ColorMix::Srgb && q.stops.len() < 9 { q.stops.len() } else { 12 };
		let mut colors = Vec::new();
		let mut alphas = Vec::new();
		for i in 0..n {
			let t = if n == q.stops.len() { q.stops[i].position.clamp(0.0, 1.0) } else { i as f32 / (n - 1) as f32 };
			let c = ramp[((t * (ramp.len() - 1) as f32).round() as usize).min(ramp.len() - 1)];
			let (v, w) = flat(if c.w > 0.0 { (c.xyz() / c.w).extend(c.w) } else { c });
			colors.extend([t, v[0], v[1], v[2]]);
			alphas.extend([t, w]);
		}
		colors.extend(alphas);
		let h = if q.focus == Vec2::ZERO { vec![0.0, 0.0] } else { vec![q.focus.length().min(0.99) * 100.0, q.focus.to_angle().to_degrees()] };
		(kind, n, vec![q.start.to_array().to_vec(), q.end.to_array().to_vec(), colors, h])
	};
	if s.fill {
		let (closed, mut ch) = curves(&geo::paths(&s));
		if !closed.is_empty() {
			let (kind, stops, more) = paint(&s.fill_paint, s.fill_color);
			ch.push(vec![a]);
			ch.extend(more);
			out.push(Elem { line: false, cap: 0, join: 0, rule: if s.fill_rule == FillRule::EvenOdd { 2 } else { 1 }, trim: false, paint: kind, stops, closed, name: s.name.clone(), ch });
		}
	}
	if !s.stroke || s.width <= 0.0 {
		return;
	}
	let (kind, stops, more) = paint(&s.stroke_paint, s.stroke_color);
	let a = a * mean(&s.opacity);
	let w = s.pressure.first().copied().unwrap_or(1.0);
	if s.pressure.iter().any(|x| (x - w).abs() > 1e-3) {
		// a line of varying width is an area
		let area = crate::boolean::line_area(&s, 0.05);
		let (closed, mut ch) = curves(&crate::boolean::to_paths(&area, 0.0, 0.1));
		if !closed.is_empty() {
			ch.push(vec![a]);
			ch.extend(more);
			out.push(Elem { line: false, cap: 0, join: 0, rule: 1, trim: false, paint: kind, stops, closed, name: s.name.clone(), ch });
		}
		return;
	}
	let (closed, mut ch) = curves(&geo::paths(&s));
	if closed.is_empty() {
		return;
	}
	let cap = match s.cap {
		CapStyle::Butt => 1,
		CapStyle::Round => 2,
		CapStyle::Square => 3,
	};
	let join = match s.join {
		JoinStyle::Miter => 1,
		JoinStyle::Round => 2,
		JoinStyle::Bevel => 3,
	};
	let trim = s.trim_start != 0.0 || s.trim_end != 1.0 || s.trim_offset != 0.0;
	ch.push(vec![a]);
	ch.extend(more);
	ch.push(vec![s.width * w]);
	ch.push(vec![s.miter_limit]);
	ch.push(if s.dash.iter().sum::<f32>() > 1e-9 { s.dash.iter().copied().chain([s.dash_offset]).collect() } else { Vec::new() });
	ch.push(vec![s.trim_start * 100.0, s.trim_end * 100.0, s.trim_offset * 360.0]);
	// a line that is written on is trimmed at some frames only: always say so when it is
	out.push(Elem { line: true, cap, join, rule: 0, trim, paint: kind, stops, closed, name: s.name.clone(), ch });
}

/// A value over the frames of a run: one number if it stays, else the keys needed to stay within `tol`.
fn keys(v: &[Vec<f32>], first: usize, tol: f32, to: &dyn Fn(&[f32]) -> Json) -> Json {
	let off = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
	let clean = |v: &[f32]| -> Vec<f32> { v.iter().map(|x| (x * 1000.0).round() / 1000.0).collect() };
	if v.iter().all(|x| off(x, &v[0]) <= tol * 0.1) {
		let k = to(&clean(&v[0]));
		// a single number is not a list
		return json!({ "a": 0, "k": match &k { Json::Array(a) if a.len() == 1 && a[0].is_number() => a[0].clone(), _ => k } });
	}
	let mut keep = vec![false; v.len()];
	(keep[0], keep[v.len() - 1]) = (true, true);
	let mut stack = vec![(0, v.len() - 1)];
	while let Some((a, b)) = stack.pop() {
		let mut worst = (tol, 0);
		for i in a + 1..b {
			let t = (i - a) as f32 / (b - a) as f32;
			let mid: Vec<f32> = v[a].iter().zip(&v[b]).map(|(x, y)| x + (y - x) * t).collect();
			let e = off(&v[i], &mid);
			if e > worst.0 {
				worst = (e, i);
			}
		}
		if worst.1 > 0 {
			keep[worst.1] = true;
			stack.extend([(a, worst.1), (worst.1, b)]);
		}
	}
	let list: Vec<usize> = (0..v.len()).filter(|i| keep[*i]).collect();
	let k: Vec<Json> = list
		.iter()
		.map(|i| {
			let s = to(&clean(&v[*i]));
			let s = if s.is_array() { s } else { json!([s]) };
			json!({ "t": first + i, "s": s, "i": { "x": [0.833], "y": [0.833] }, "o": { "x": [0.167], "y": [0.167] } })
		})
		.collect();
	json!({ "a": 1, "k": k })
}
fn element(run: &[&Elem], first: usize) -> Json {
	let e = run[0];
	let prop = |c: usize, r: std::ops::Range<usize>, tol: f32, to: &dyn Fn(&[f32]) -> Json| keys(&run.iter().map(|e| e.ch[c][r.clone()].to_vec()).collect::<Vec<_>>(), first, tol, to);
	let whole = |c: usize, tol: f32| prop(c, 0..e.ch[c].len(), tol, &|v| json!(v));
	let mut it: Vec<Json> = Vec::new();
	let n = e.closed.len();
	for (i, closed) in e.closed.iter().enumerate() {
		let to = |v: &[f32]| {
			let part = |k: usize| v.as_chunks::<6>().0.iter().map(|c| [c[k], c[k + 1]]).collect::<Vec<_>>();
			json!({ "c": closed, "v": part(0), "i": part(2), "o": part(4) })
		};
		it.push(json!({ "ty": "sh", "ks": prop(i, 0..e.ch[i].len(), 0.05, &to) }));
	}
	let shift = if e.paint == 0 { 2 } else { 4 };
	if e.trim || (e.line && run.iter().any(|e| e.trim)) {
		let c = n + 1 + shift + 3;
		it.push(json!({ "ty": "tm", "m": 1, "s": prop(c, 0..1, 0.02, &|v| json!(v)), "e": prop(c, 1..2, 0.02, &|v| json!(v)), "o": prop(c, 2..3, 0.1, &|v| json!(v)) }));
	}
	let mut p = json!({ "o": whole(n, 0.1) });
	if e.paint == 0 {
		p["ty"] = json!(if e.line { "st" } else { "fl" });
		p["c"] = prop(n + 1, 0..3, 0.002, &|v| json!([v[0], v[1], v[2], 1]));
		// the opacity of the colour joins that of the stroke
		p["o"] = keys(&run.iter().map(|e| vec![e.ch[n][0] * e.ch[n + 2][0] * 0.01]).collect::<Vec<_>>(), first, 0.1, &|v| json!(v));
	} else {
		p["ty"] = json!(if e.line { "gs" } else { "gf" });
		p["t"] = json!(e.paint);
		p["s"] = whole(n + 1, 0.05);
		p["e"] = whole(n + 2, 0.05);
		p["g"] = json!({ "p": e.stops, "k": whole(n + 3, 0.002) });
		if e.paint == 2 {
			p["h"] = prop(n + 4, 0..1, 0.1, &|v| json!(v));
			p["a"] = prop(n + 4, 1..2, 0.1, &|v| json!(v));
		}
	}
	if e.line {
		let c = n + 1 + shift;
		p["w"] = whole(c, 0.02);
		p["lc"] = json!(e.cap);
		p["lj"] = json!(e.join);
		p["ml"] = json!(e.ch[c + 1][0]);
		let d = e.ch[c + 2].len();
		if d > 0 {
			let one = |i: usize, n: &str| json!({ "n": n, "v": prop(c + 2, i..i + 1, 0.05, &|v| json!(v)) });
			p["d"] = (0..d).map(|i| one(i, if i == d - 1 { "o" } else if i % 2 == 0 { "d" } else { "g" })).collect();
		}
	} else {
		p["r"] = json!(e.rule);
	}
	it.push(p);
	let still = |v: Json| json!({ "a": 0, "k": v });
	it.push(json!({ "ty": "tr", "p": still(json!([0, 0])), "a": still(json!([0, 0])), "s": still(json!([100, 100])), "r": still(json!(0)), "o": still(json!(100)) }));
	json!({ "ty": "gr", "nm": e.name, "it": it })
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn keyed_shape() {
		crate::init();
		let mut d = Document::new();
		let set = |k: &str, v: f64| (k.to_string(), Value::Float(v));
		let s = Stroke { name: "box".into(), kind: "rectangle".into(), fill: true, stroke: false, fill_color: Vec4::new(1.0, 0.0, 0.0, 0.5), params: [set("width", 100.0), set("height", 50.0)].into(), ..Default::default() };
		let line = Stroke { name: "line".into(), points: vec![Vec3::ZERO, Vec3::new(100.0, 0.0, 0.0)].into(), width: 4.0, ..Default::default() };
		let f = |n: i32, s: Vec<Stroke>| DrawingFrame { frame: n, strokes: s.into(), ..Default::default() };
		let layers = vec![
			DrawingLayer { name: "a".into(), frames: vec![f(1, vec![s, line.clone()])], ..Default::default() },
			DrawingLayer { name: "hand".into(), opacity: 0.5, blend: BlendMode::Multiply, frames: vec![f(1, vec![line.clone()]), f(5, vec![line.clone(), line])], ..Default::default() },
		];
		let id = d.add(Drawing { layers, screen_space: true, canvas: Vec2::new(200.0, 100.0), ..Default::default() });
		crate::keys::set(&mut d, id, "layers/a/frames/0/strokes/line/trim_end", &[(1.0, 0.0, "linear"), (11.0, 1.0, "linear")]);
		crate::keys::set(&mut d, id, "layers/a/frames/0/strokes/box/params/width", &[(1.0, 100.0, "linear"), (6.0, 50.0, "linear"), (11.0, 100.0, "linear")]);
		let (j, lost) = export(&d, id, &Export { start: 1.0, end: 11.0, scale: None, size: None, object: Id::NONE, camera: None }).unwrap();
		assert!(lost.is_empty());
		assert_eq!((j["w"].as_i64(), j["h"].as_i64(), j["op"].as_i64()), (Some(200), Some(100), Some(11)));
		// two layers for the hand-drawn change, on top of the first
		let l = j["layers"].as_array().unwrap();
		assert_eq!(l.iter().map(|l| (l["nm"].as_str().unwrap(), l["ip"].as_i64().unwrap(), l["op"].as_i64().unwrap())).collect::<Vec<_>>(), [("hand", 4, 11), ("hand", 0, 4), ("a", 0, 11)]);
		assert_eq!((l[0]["ks"]["o"]["k"].as_f64(), l[0]["bm"].as_i64()), (Some(50.0), Some(1)));
		let shapes = l[2]["shapes"].as_array().unwrap();
		assert_eq!(shapes[0]["nm"], "line");
		let tm = &shapes[0]["it"][1];
		assert_eq!((tm["ty"].as_str(), tm["e"]["a"].as_i64(), tm["e"]["k"].as_array().unwrap().len()), (Some("tm"), Some(1), 2));
		let sh = &shapes[1]["it"][0]["ks"]["k"];
		assert_eq!(sh.as_array().unwrap().iter().map(|k| k["t"].as_i64().unwrap()).collect::<Vec<_>>(), [0, 5, 10]);
		assert_eq!(shapes[1]["it"][1]["o"]["k"].as_f64(), Some(50.0));
	}
}
