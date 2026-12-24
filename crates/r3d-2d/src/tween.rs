//! One drawing turning into another: strokes are paired by name, order or likeness, then blended point by point.
use crate::geo::{self, Knot, Path};
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::{Easing, FCurve, Interp, Keyframe, Paint, PaintKind, PropMap, Stroke};

/// Share of the way at `u` for a kind of interpolation, by the same curves the timeline uses.
pub fn ease(i: Interp, e: Easing, u: f32) -> f32 {
	match i {
		Interp::Constant => return if u >= 1.0 { 1.0 } else { 0.0 },
		Interp::Linear => return u,
		_ => {}
	}
	if i == Interp::Bezier || i == Interp::Monotone {
		// one segment has no neighbours to take a slope from: slow in, slow out, unless told otherwise
		return match e {
			Easing::EaseIn => u * u * u,
			Easing::EaseOut => 1.0 - (1.0 - u).powi(3),
			_ => u * u * (3.0 - 2.0 * u),
		};
	}
	let key = |f: f64| Keyframe { easing: e, ..Keyframe::with(f, f, i) };
	r3d_anim::curve::eval(&FCurve { keys: vec![key(0.0), key(1.0)].into(), ..Default::default() }, u as f64) as f32
}

/// Named ways to get from 0 to 1, for modifiers and presets.
pub const CURVES: &[&str] = &["linear", "smooth", "ease_in", "ease_out", "ease_in_out", "expo_in", "expo_out", "expo_in_out", "back_in", "back_out", "bounce_out", "elastic_out", "hold"];
pub fn curve(name: &str, u: f32) -> f32 {
	let cubic = |i: Interp, e| ease(i, e, u);
	match name {
		"smooth" => u * u * (3.0 - 2.0 * u),
		"ease_in" => u * u * u,
		"ease_out" => 1.0 - (1.0 - u).powi(3),
		"ease_in_out" => if u < 0.5 { 4.0 * u * u * u } else { 1.0 - (2.0 - 2.0 * u).powi(3) * 0.5 },
		"expo_in" => cubic(Interp::Expo, Easing::EaseIn),
		"expo_out" => cubic(Interp::Expo, Easing::EaseOut),
		"expo_in_out" => cubic(Interp::Expo, Easing::EaseInOut),
		"back_in" => u * u * (2.70158 * u - 1.70158),
		"back_out" => 1.0 + (u - 1.0).powi(2) * (2.70158 * (u - 1.0) + 1.70158),
		"bounce_out" => cubic(Interp::Bounce, Easing::EaseOut),
		"elastic_out" => cubic(Interp::Elastic, Easing::EaseOut),
		"hold" => (u >= 1.0) as u8 as f32,
		_ => u,
	}
}

/// How strokes find each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Match {
	/// by name, then by order when the counts agree, else by likeness
	#[default]
	Auto,
	Order,
	Likeness,
}
struct Look {
	mid: Vec3,
	len: f32,
	size: f32,
	closed: bool,
}
fn look(s: &Stroke) -> Look {
	let n = s.points.len().max(1) as f32;
	let (a, b) = geo::bounds(s).unwrap_or_default();
	let len = s.points.windows(2).map(|w| w[0].distance(w[1])).sum();
	Look { mid: s.points.iter().copied().sum::<Vec3>() / n + s.location, len, size: (b - a).length(), closed: s.cyclic }
}
/// Pairs of stroke numbers; a stroke without a partner stands alone.
pub fn pairs(a: &[Stroke], b: &[Stroke], how: Match) -> Vec<(Option<usize>, Option<usize>)> {
	let mut out = Vec::new();
	let mut free_b = vec![true; b.len()];
	let mut left: Vec<usize> = Vec::new();
	for (i, s) in a.iter().enumerate() {
		let named = (how == Match::Auto && !s.name.is_empty()).then(|| b.iter().position(|t| t.name == s.name)).flatten().filter(|j| free_b[*j]);
		match named {
			Some(j) => {
				free_b[j] = false;
				out.push((Some(i), Some(j)));
			}
			None => left.push(i),
		}
	}
	let mut rest: Vec<usize> = (0..b.len()).filter(|j| free_b[*j]).collect();
	if how == Match::Order || (how == Match::Auto && left.len() == rest.len()) {
		let n = left.len().min(rest.len());
		out.extend((0..n).map(|i| (Some(left[i]), Some(rest[i]))));
		left.drain(..n);
		rest.drain(..n);
	} else {
		// the most alike pair first
		let (la, lb): (Vec<Look>, Vec<Look>) = (left.iter().map(|i| look(&a[*i])).collect(), rest.iter().map(|j| look(&b[*j])).collect());
		let mut cost: Vec<(f32, usize, usize)> = Vec::with_capacity(la.len() * lb.len());
		for (i, x) in la.iter().enumerate() {
			for (j, y) in lb.iter().enumerate() {
				cost.push((x.mid.distance(y.mid) + (x.len - y.len).abs() * 0.5 + (x.size - y.size).abs() + if x.closed != y.closed { x.size + y.size } else { 0.0 }, i, j));
			}
		}
		cost.sort_by(|p, q| p.0.total_cmp(&q.0));
		let (mut ua, mut ub) = (vec![false; la.len()], vec![false; lb.len()]);
		for (_, i, j) in cost {
			if !ua[i] && !ub[j] {
				(ua[i], ub[j]) = (true, true);
				out.push((Some(left[i]), Some(rest[j])));
			}
		}
		left = left.iter().enumerate().filter(|(i, _)| !ua[*i]).map(|x| *x.1).collect();
		rest = rest.iter().enumerate().filter(|(j, _)| !ub[*j]).map(|x| *x.1).collect();
	}
	out.extend(left.into_iter().map(|i| (Some(i), None)));
	out.extend(rest.into_iter().map(|j| (None, Some(j))));
	// painted in the order of the first drawing, newcomers where the second has them
	out.sort_by_key(|p| p.0.or(p.1).unwrap_or(0) * 2 + p.0.is_none() as usize);
	out
}

pub fn between(a: &[Stroke], b: &[Stroke], t: f32) -> Vec<Stroke> {
	blend(a, b, t, Match::Auto)
}
/// The drawing `t` of the way from `a` to `b`. 0 and 1 give the drawings themselves.
pub fn blend(a: &[Stroke], b: &[Stroke], t: f32, how: Match) -> Vec<Stroke> {
	if t == 0.0 {
		return a.to_vec();
	}
	if t == 1.0 {
		return b.to_vec();
	}
	pairs(a, b, how)
		.into_iter()
		.map(|p| match p {
			(Some(i), Some(j)) => stroke(&a[i], &b[j], t),
			(Some(i), None) => fade(&a[i], t),
			(None, Some(j)) => fade(&b[j], 1.0 - t),
			_ => unreachable!(),
		})
		.collect()
}
/// A stroke without a partner melts away.
fn fade(s: &Stroke, t: f32) -> Stroke {
	Stroke { alpha: s.alpha * (1.0 - t).clamp(0.0, 1.0), ..s.clone() }
}
fn mix(a: f32, b: f32, t: f32) -> f32 {
	a + (b - a) * t
}
fn paint(a: &Paint, b: &Paint, ca: Vec4, cb: Vec4, t: f32) -> Paint {
	if a == b {
		return a.clone();
	}
	// a plain colour takes part as a gradient of one colour
	let fill = |p: &Paint, o: &Paint, c: Vec4| if p.kind == PaintKind::Solid { Paint { stops: o.stops.iter().map(|s| r3d_core::GradientStop { color: c, ..s.clone() }).collect(), ..o.clone() } } else { p.clone() };
	let (x, y) = (fill(a, b, ca), fill(b, a, cb));
	if x.kind != y.kind || x.stops.len() != y.stops.len() || x.relative != y.relative {
		return if t < 0.5 { a.clone() } else { b.clone() };
	}
	Paint {
		stops: x.stops.iter().zip(&y.stops).map(|(p, q)| r3d_core::GradientStop { position: mix(p.position, q.position, t), color: p.color.lerp(q.color, t) }).collect(),
		start: x.start.lerp(y.start, t),
		end: x.end.lerp(y.end, t),
		side: x.side.lerp(y.side, t),
		focus: x.focus.lerp(y.focus, t),
		..if t < 0.5 { x } else { y }
	}
}
fn params(a: &PropMap, b: &PropMap, t: f32) -> PropMap {
	a.iter().map(|(k, v)| (k.clone(), b.get(k).map_or_else(|| v.clone(), |w| v.lerp(w, t as f64)))).collect()
}
pub fn stroke(a: &Stroke, b: &Stroke, t: f32) -> Stroke {
	let mut s = if t < 0.5 { a.clone() } else { b.clone() };
	s.alpha = mix(a.alpha, b.alpha, t);
	s.location = a.location.lerp(b.location, t);
	s.rotation = mix(a.rotation, b.rotation, t);
	s.scale = a.scale.lerp(b.scale, t);
	s.pivot = a.pivot.lerp(b.pivot, t);
	s.width = mix(if a.stroke { a.width } else { 0.0 }, if b.stroke { b.width } else { 0.0 }, t);
	s.stroke = a.stroke || b.stroke;
	s.stroke_color = if a.stroke == b.stroke { a.stroke_color.lerp(b.stroke_color, t) } else if a.stroke { a.stroke_color } else { b.stroke_color };
	s.hardness = mix(a.hardness, b.hardness, t);
	if a.fill != b.fill {
		// a fill that only one of them has fades
		let (f, k) = if a.fill { (a, 1.0 - t) } else { (b, t) };
		s.fill = true;
		s.fill_color = f.fill_color * Vec4::new(1.0, 1.0, 1.0, k);
		s.fill_paint = f.fill_paint.clone();
		s.fill_paint.stops.iter_mut().for_each(|x| x.color.w *= k);
	} else {
		s.fill_color = a.fill_color.lerp(b.fill_color, t);
		s.fill_paint = paint(&a.fill_paint, &b.fill_paint, a.fill_color, b.fill_color, t);
	}
	s.stroke_paint = paint(&a.stroke_paint, &b.stroke_paint, a.stroke_color, b.stroke_color, t);
	s.trim_start = mix(a.trim_start, b.trim_start, t);
	s.trim_end = mix(a.trim_end, b.trim_end, t);
	s.trim_offset = mix(a.trim_offset, b.trim_offset, t);
	if a.dash.len() == b.dash.len() {
		s.dash = a.dash.iter().zip(&b.dash).map(|(x, y)| mix(*x, *y, t)).collect();
	}
	s.dash_offset = mix(a.dash_offset, b.dash_offset, t);
	if a.modifiers.len() == b.modifiers.len() && a.modifiers.iter().zip(&b.modifiers).all(|(x, y)| x.kind == y.kind) {
		for (m, (x, y)) in s.modifiers.iter_mut().zip(a.modifiers.iter().zip(&b.modifiers)) {
			m.params = params(&x.params, &y.params, t);
		}
	}
	if a.kind == b.kind && !a.kind.is_empty() {
		// two live shapes of a kind stay live
		s.params = params(&a.params, &b.params, t);
		return s;
	}
	let (x, y) = (crate::shape::bake(a), crate::shape::bake(b));
	s.kind.clear();
	s.params.clear();
	let (pa, pb) = (geo::paths(&x), geo::paths(&y));
	let size = |p: &[Path]| p.iter().flat_map(|p| &p.knots).fold((Vec3::MAX, Vec3::MIN), |b, k| (b.0.min(k.p), b.1.max(k.p)));
	let (sa, sb) = (size(&pa), size(&pb));
	let tol = ((sa.1 - sa.0).length().max((sb.1 - sb.0).length()) * 2e-4).max(1e-9);
	let n = pa.len().max(pb.len());
	let list: Vec<Path> = (0..n)
		.filter_map(|i| match (pa.get(i), pb.get(i)) {
			(Some(p), Some(q)) => Some(path(p, q, t, tol)),
			(Some(p), None) => Some(shrink(p, t)),
			(None, Some(q)) => Some(shrink(q, 1.0 - t)),
			_ => None,
		})
		.collect();
	let groups_match = a.groups.keys().eq(b.groups.keys());
	if !groups_match {
		s.groups.clear();
	}
	// rebuild the arrays from the knots; which of them exist follows from their values
	(s.pressure, s.opacity, s.colors) = Default::default();
	geo::set_paths(&mut s, &list);
	s.cyclic = a.cyclic && b.cyclic || (if t < 0.5 { a.cyclic } else { b.cyclic });
	s
}
/// A hole or island that only one drawing has closes up.
fn shrink(p: &Path, t: f32) -> Path {
	let mid = p.knots.iter().map(|k| k.p).sum::<Vec3>() / p.knots.len().max(1) as f32;
	let mut p = p.clone();
	p.knots.iter_mut().for_each(|k| k.map(|q| q.lerp(mid, t)));
	p
}
fn blended(a: &Knot, b: &Knot, t: f32) -> Knot {
	let mut k = a.mix(b, t);
	(k.l, k.r) = (a.l.lerp(b.l, t), a.r.lerp(b.r, t));
	k
}
pub fn path(a: &Path, b: &Path, t: f32, tol: f32) -> Path {
	if a.knots.is_empty() || b.knots.is_empty() {
		return if a.knots.is_empty() { b.clone() } else { a.clone() };
	}
	let mut b = b.clone();
	// both must run the same way round
	if a.closed && b.closed {
		let area = |p: &Path| geo::area(&p.flat(tol * 50.0).points().iter().map(|p| p.truncate()).collect::<Vec<Vec2>>());
		if area(a) * area(&b) < 0.0 {
			b.reverse();
		}
	} else if !a.closed && !b.closed && a.knots.len() > 1 && b.knots.len() > 1 {
		let e = |p: &Path| (p.knots[0].p, p.knots[p.knots.len() - 1].p);
		let ((a0, a1), (b0, b1)) = (e(a), e(&b));
		let (keep, turn) = (a0.distance(b0) + a1.distance(b1), a0.distance(b1) + a1.distance(b0));
		// only when it is plainly the other way round: hands do draw loops
		if turn < keep * 0.5 {
			b.reverse();
		}
	}
	if a.knots.len() == b.knots.len() && a.closed == b.closed {
		if a.closed {
			align(a, &mut b);
		}
		return Path { knots: a.knots.iter().zip(&b.knots).map(|(x, y)| blended(x, y, t)).collect(), closed: a.closed };
	}
	let a = a.flat(tol);
	let mut b = b.flat(tol);
	if a.closed && b.closed {
		align(&a, &mut b);
	}
	// every corner of both gets a partner at the same share of the length, so neither shape loses anything
	let (sa, sb) = (shares(&a), shares(&b));
	let mut u: Vec<f32> = sa.iter().chain(&sb).copied().collect();
	u.sort_by(f32::total_cmp);
	u.dedup_by(|x, y| (*x - *y).abs() < 1e-6);
	let closed = a.closed && b.closed;
	if closed && u.last().is_some_and(|x| *x >= 1.0 - 1e-6) {
		u.pop();
	}
	let knots = u.into_iter().map(|u| at(&a, &sa, u).mix(&at(&b, &sb, u), t)).collect();
	Path { knots, closed }
}
/// Turn the start of a closed path to where the two lie best on each other.
fn align(a: &Path, b: &mut Path) {
	let n = b.knots.len();
	let (sa, sb) = (shares(a), shares(b));
	const K: usize = 24;
	let mean = |p: &Path| p.knots.iter().map(|k| k.p).sum::<Vec3>() / p.knots.len() as f32;
	let (ma, mb) = (mean(a), mean(b));
	let pa: Vec<Vec3> = (0..K).map(|i| at(a, &sa, i as f32 / K as f32).p - ma).collect();
	let mut best = (f32::MAX, 0);
	let step = n.div_ceil(256);
	for o in (0..n).step_by(step) {
		let c: f32 = (0..K).map(|i| pa[i].distance_squared(at(b, &sb, (sb[o] + i as f32 / K as f32).fract()).p - mb)).sum();
		if c < best.0 * 0.999 {
			best = (c, o);
		}
	}
	b.knots.rotate_left(best.1);
}
/// Where the knots stand along the path, 0 to 1. Closed paths get one more entry for the way back.
fn shares(p: &Path) -> Vec<f32> {
	let mut v = vec![0.0];
	let mut d = 0.0;
	for i in 0..p.segs() {
		let (a, b) = p.seg(i);
		d += a.p.distance(b.p);
		v.push(d);
	}
	if d > 0.0 {
		v.iter_mut().for_each(|x| *x /= d);
	} else {
		let n = v.len();
		v.iter_mut().enumerate().for_each(|(i, x)| *x = i as f32 / (n - 1).max(1) as f32);
	}
	v
}
fn at(p: &Path, s: &[f32], u: f32) -> Knot {
	if p.knots.len() < 2 {
		return p.knots[0].clone();
	}
	let i = s.partition_point(|v| *v <= u).clamp(1, s.len() - 1);
	let l = s[i] - s[i - 1];
	let (a, b) = p.seg(i - 1);
	a.mix(b, if l > 0.0 { ((u - s[i - 1]) / l).clamp(0.0, 1.0) } else { 0.0 })
}

#[cfg(test)]
mod tests {
	use super::*;
	fn line(p: &[(f32, f32)], closed: bool) -> Stroke {
		Stroke { points: p.iter().map(|p| Vec3::new(p.0, p.1, 0.0)).collect(), cyclic: closed, ..Default::default() }
	}
	/// every point of `a` lies on `b`
	fn on(a: &Stroke, b: &Stroke) -> f32 {
		let l = &geo::lines(b, 1e-4)[0];
		let n = l.p.len();
		a.points.iter().map(|p| (0..l.view().segs()).map(|i| geo::seg_dist(p.truncate(), l.p[i].truncate(), l.p[(i + 1) % n].truncate()).0).fold(f32::MAX, f32::min)).fold(0.0, f32::max)
	}
	#[test]
	fn ends_are_the_drawings_and_the_way_is_continuous() {
		let a = [line(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)], true), line(&[(3.0, 0.0), (4.0, 0.0)], false)];
		let b = [line(&[(5.0, 5.0), (6.0, 7.0), (4.0, 7.0)], true), line(&[(3.0, 1.0), (3.5, 1.5), (4.0, 1.0)], false)];
		assert_eq!(between(&a, &b, 0.0), a);
		assert_eq!(between(&a, &b, 1.0), b);
		let near = between(&a, &b, 1e-4);
		assert!(on(&near[0], &a[0]) < 2e-3 && on(&a[0], &near[0]) < 2e-3 && on(&near[1], &a[1]) < 2e-3);
		let near = between(&a, &b, 1.0 - 1e-4);
		assert!(on(&near[0], &b[0]) < 2e-3 && on(&b[0], &near[0]) < 2e-3 && on(&b[1], &near[1]) < 2e-3);
	}
	#[test]
	fn likeness_finds_partners() {
		let a = [line(&[(0.0, 0.0), (1.0, 0.0)], false), line(&[(10.0, 0.0), (11.0, 0.0)], false)];
		let b = [line(&[(10.0, 1.0), (11.0, 1.0)], false), line(&[(0.0, 1.0), (1.0, 1.0)], false), line(&[(50.0, 0.0), (51.0, 0.0)], false)];
		let p = pairs(&a, &b, Match::Auto);
		assert!(p.contains(&(Some(0), Some(1))) && p.contains(&(Some(1), Some(0))) && p.contains(&(None, Some(2))), "{p:?}");
	}
	#[test]
	fn eases_start_and_end_right() {
		use r3d_core::Easing::*;
		for i in [Interp::Linear, Interp::Bezier, Interp::Sine, Interp::Cubic, Interp::Expo, Interp::Back, Interp::Bounce, Interp::Elastic] {
			for e in [Auto, EaseIn, EaseOut, EaseInOut] {
				assert!(ease(i, e, 0.0).abs() < 2e-3 && (ease(i, e, 1.0) - 1.0).abs() < 2e-3, "{i:?} {e:?}");
			}
		}
	}
}
