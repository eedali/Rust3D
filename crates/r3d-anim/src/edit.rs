//! Changing F-curves: keys in and out, moved, smoothed, thinned out. Functions of one curve; the commands sit on top.
//!
//! Afterwards a curve is always sorted and has one key per frame.
use crate::curve::{bezier_u, eval, handles, range, raw, update_handles};
use r3d_core::{Easing, FCurve, HandleType, Interp, KeyKind, Keyframe, Samples};

/// Keys closer than this are the same key.
pub const SAME: f64 = 1e-3;

pub fn find(c: &FCurve, frame: f64) -> Option<usize> {
	let i = c.keys.partition_point(|k| k.frame < frame - SAME);
	c.keys.get(i).filter(|k| (k.frame - frame).abs() <= SAME).map(|_| i)
}
/// Put a key in. On top of another key only the value changes, so its handles and easing stay. Without a wish for the
/// interpolation a new key takes that of the key before it.
pub fn insert(c: &mut FCurve, frame: f64, value: f64, interp: Option<Interp>) -> usize {
	let i = match find(c, frame) {
		Some(i) => {
			c.keys[i].value = value;
			if let Some(m) = interp {
				c.keys[i].interp = m;
			}
			i
		}
		None => {
			let i = c.keys.partition_point(|k| k.frame < frame);
			let near = i.checked_sub(1).or(Some(0)).and_then(|j| c.keys.get(j)).map(|k| k.interp);
			c.keys.insert(i, Keyframe::with(frame, value, interp.or(near).unwrap_or_default()));
			i
		}
	};
	update_handles(c);
	i
}
/// A key on the curve that leaves its shape alone (exactly for constant, linear and Bezier segments).
pub fn insert_on(c: &mut FCurve, frame: f64) -> usize {
	if let Some(i) = find(c, frame) {
		return i;
	}
	let v = raw(c, frame);
	let i = c.keys.partition_point(|k| k.frame < frame);
	let mut k = Keyframe::with(frame, v, i.checked_sub(1).map_or(Interp::Bezier, |j| c.keys[j].interp));
	if i > 0 && i < c.keys.len() && k.interp == Interp::Bezier {
		let (a, b) = (c.keys[i - 1].clone(), c.keys[i].clone());
		let (u, [x1, y1, x2, y2]) = (bezier_u(&a, &b, frame), handles(&a, &b));
		let h = b.frame - a.frame;
		// de Casteljau
		let cut = |p0: f64, p1: f64, p2: f64, p3: f64| {
			let l = |a: f64, b: f64| a + (b - a) * u;
			let (q0, q1, q2) = (l(p0, p1), l(p1, p2), l(p2, p3));
			let (r0, r1) = (l(q0, q1), l(q1, q2));
			(q0, r0, l(r0, r1), r1, q2)
		};
		let x = cut(0.0, x1, h + x2, h);
		let y = cut(a.value, a.value + y1, b.value + y2, b.value);
		let free = |t: &mut HandleType| *t = if *t == HandleType::Aligned { HandleType::Aligned } else { HandleType::Free };
		let (p, n) = (&mut c.keys[i - 1], x.2);
		(p.right_x, p.right_y) = (x.0, y.0 - a.value);
		free(&mut p.right_type);
		let q = &mut c.keys[i];
		(q.left_x, q.left_y) = (x.4 - h, y.4 - b.value);
		free(&mut q.left_type);
		(k.left_x, k.left_y, k.right_x, k.right_y) = (x.1 - n, y.1 - y.2, x.3 - n, y.3 - y.2);
		(k.left_type, k.right_type) = (HandleType::Aligned, HandleType::Aligned);
		k.value = y.2;
	}
	c.keys.insert(i, k);
	update_handles(c);
	i
}
/// Move keys about: `f` changes the picked ones, which then replace whatever they land on. Returns their new places.
pub fn rework(c: &mut FCurve, picks: &[usize], mut f: impl FnMut(usize, &mut Keyframe)) -> Vec<usize> {
	let list: &mut Vec<Keyframe> = &mut c.keys;
	picks.iter().for_each(|i| if let Some(k) = list.get_mut(*i) { f(*i, k) });
	if list.windows(2).all(|w| w[1].frame - w[0].frame > SAME) {
		// nothing met: every key is still where it was
		let n = list.len();
		update_handles(c);
		return picks.iter().copied().filter(|i| *i < n).collect();
	}
	let mut mark = vec![false; c.keys.len()];
	picks.iter().for_each(|i| if let Some(m) = mark.get_mut(*i) { *m = true });
	let mut list: Vec<(Keyframe, bool)> = std::mem::take(&mut c.keys).into_iter().zip(mark).collect();
	list.sort_by(|a, b| a.0.frame.total_cmp(&b.0.frame));
	let mut out: Vec<(Keyframe, bool)> = Vec::with_capacity(list.len());
	for k in list {
		match out.last_mut() {
			Some(l) if (l.0.frame - k.0.frame).abs() <= SAME => {
				if k.1 || !l.1 {
					*l = k;
				}
			}
			_ => out.push(k),
		}
	}
	let at = out.iter().enumerate().filter(|k| k.1.1).map(|k| k.0).collect();
	c.keys = out.into_iter().map(|k| k.0).collect();
	update_handles(c);
	at
}
/// Pull one handle of a key. An automatic one becomes aligned, and the handle on the other side turns with it.
pub fn move_handle(k: &mut Keyframe, left: bool, frames: f64, value: f64) {
	use HandleType::*;
	let bound = |t: HandleType| match t { Auto | AutoClamped => Aligned, Vector => Free, t => t };
	(k.left_type, k.right_type) = (bound(k.left_type), bound(k.right_type));
	let (x, y) = if left { ((k.left_x + frames).min(0.0), k.left_y + value) } else { ((k.right_x + frames).max(0.0), k.right_y + value) };
	if left { (k.left_x, k.left_y) = (x, y) } else { (k.right_x, k.right_y) = (x, y) }
	if (k.left_type, k.right_type) == (Aligned, Aligned) && x.abs() > 1e-6 {
		if left { k.right_y = k.right_x * y / x } else { k.left_y = k.left_x * y / x }
	}
}
pub fn remove(c: &mut FCurve, picks: &[usize]) {
	let mut i = 0;
	c.keys.retain(|_| {
		i += 1;
		!picks.contains(&(i - 1))
	});
	update_handles(c);
}
/// Only what happens from frame `a` to `b`, in the same shape. An infinite end leaves that side as it is.
pub fn trim(c: &mut FCurve, a: f64, b: f64) {
	if let Some(s) = &mut c.samples {
		let n = s.grid.len().min(s.values.len());
		let (lo, hi) = (s.grid[..n].partition_point(|x| *x < a), s.grid[..n].partition_point(|x| *x <= b));
		let (va, vb) = (crate::curve::sample(s, a), crate::curve::sample(s, b));
		let (mut g, mut v) = (s.grid[lo..hi.max(lo)].to_vec(), s.values[lo..hi.max(lo)].to_vec());
		if a.is_finite() && g.first().is_none_or(|x| *x > a) {
			g.insert(0, a);
			v.insert(0, va);
		}
		if b.is_finite() && g.last().is_none_or(|x| *x < b) {
			g.push(b);
			v.push(vb);
		}
		*s = Samples { grid: g.into(), values: v.into() };
		return;
	}
	if c.keys.is_empty() {
		return;
	}
	for end in [a, b].into_iter().filter(|x| x.is_finite()) {
		insert_on(c, end);
	}
	c.keys.retain(|k| k.frame >= a - SAME && k.frame <= b + SAME);
}
/// Read the finished curve (modifiers included) every `step` frames.
pub fn bake(c: &FCurve, a: f64, b: f64, step: f64) -> Samples {
	let n = ((b - a) / step.max(1e-3) + 1e-6).floor().max(0.0) as usize;
	let mut g: Vec<f64> = (0..=n).map(|i| a + i as f64 * step.max(1e-3)).collect();
	if g.last().is_some_and(|l| b - l > SAME) {
		g.push(b);
	}
	Samples { values: g.iter().map(|t| eval(c, *t)).collect(), grid: g.into() }
}
/// One key per sample.
pub fn to_keys(s: &Samples, interp: Interp) -> Vec<Keyframe> {
	s.grid.iter().zip(s.values.iter()).map(|(f, v)| Keyframe { kind: KeyKind::Generated, ..Keyframe::with(*f, *v, interp) }).collect()
}

/// Neighbouring picks as runs of indices, first and last.
fn runs(picks: &[usize]) -> Vec<(usize, usize)> {
	let mut p = picks.to_vec();
	p.sort_unstable();
	p.dedup();
	let mut out: Vec<(usize, usize)> = Vec::new();
	for i in p {
		match out.last_mut() {
			Some(r) if r.1 + 1 == i => r.1 = i,
			_ => out.push((i, i)),
		}
	}
	out
}

/// Fewer keys with an error of at most `tol` at the old keys and at every frame between them. Cubic pieces with the
/// slopes of the curve, split where they are furthest off (after Schneider, "An Algorithm for Automatically Fitting
/// Digitized Curves", Graphics Gems 1990). Returns the largest error.
pub fn decimate(c: &mut FCurve, picks: &[usize], tol: f64) -> f64 {
	let mut worst = 0f64;
	for (i0, i1) in runs(picks).into_iter().rev().filter(|r| r.1 > r.0 + 1) {
		let (keys, err) = fit(c, i0, i1, tol);
		worst = worst.max(err);
		c.keys.splice(i0..=i1, keys);
	}
	update_handles(c);
	worst
}
/// Thin out to a share of the picked keys, with the smallest error that allows it.
pub fn decimate_ratio(c: &mut FCurve, picks: &[usize], keep: f64) -> f64 {
	let want = (picks.len() as f64 * keep.clamp(0.0, 1.0)).ceil().max(2.0) as usize;
	if picks.len() <= want {
		return 0.0;
	}
	let count = |tol: f64| {
		let mut t = c.clone();
		decimate(&mut t, picks, tol);
		t.keys.len() + picks.len() - c.keys.len()
	};
	let (lo_v, hi_v) = c.keys.iter().fold((f64::MAX, f64::MIN), |a, k| (a.0.min(k.value), a.1.max(k.value)));
	let (mut lo, mut hi) = (0.0, (hi_v - lo_v).max(1e-9) * 4.0);
	for _ in 0..32 {
		let m = 0.5 * (lo + hi);
		if count(m) > want { lo = m } else { hi = m }
	}
	decimate(c, picks, hi)
}
fn fit(c: &FCurve, i0: usize, i1: usize, tol: f64) -> (Vec<Keyframe>, f64) {
	let k = &c.keys[i0..=i1];
	let (a, b) = (k[0].frame, k[k.len() - 1].frame);
	let mut s: Vec<(f64, f64)> = k.iter().map(|k| (k.frame, k.value)).collect();
	if k.windows(2).any(|w| w[1].frame - w[0].frame > 1.5) {
		// on every frame, but keys that lie years apart do not fill the memory
		let (from, step) = (a.ceil(), ((b - a) / 1e5).ceil().max(1.0));
		s.extend((0..=((b.floor() - from) / step) as i64).map(|i| from + i as f64 * step).map(|t| (t, raw(c, t))));
		s.sort_by(|x, y| x.0.total_cmp(&y.0));
		s.dedup_by(|x, y| (x.0 - y.0).abs() <= SAME);
	}
	let n = s.len();
	let slope: Vec<f64> = (0..n)
		.map(|i| {
			let d = |i: usize, j: usize| (s[j].1 - s[i].1) / (s[j].0 - s[i].0);
			if n < 3 {
				d(0, n - 1)
			} else if i == 0 {
				2.0 * d(0, 1) - d(0, 2)
			} else if i == n - 1 {
				2.0 * d(n - 2, n - 1) - d(n - 3, n - 1)
			} else {
				// parabola through the three points
				let (h0, h1) = (s[i].0 - s[i - 1].0, s[i + 1].0 - s[i].0);
				(d(i - 1, i) * h1 + d(i, i + 1) * h0) / (h0 + h1)
			}
		})
		.collect();
	let off = |p: usize, q: usize| -> (f64, usize) {
		let h = s[q].0 - s[p].0;
		let mut worst = (0.0, p);
		for (i, x) in s.iter().enumerate().take(q).skip(p + 1) {
			let u = (x.0 - s[p].0) / h;
			let v = 1.0 - u;
			let y = v * v * (1.0 + 2.0 * u) * s[p].1 + u * u * (3.0 - 2.0 * u) * s[q].1 + u * v * h * (v * slope[p] - u * slope[q]);
			let e = (y - x.1).abs();
			if e > worst.0 {
				worst = (e, i);
			}
		}
		worst
	};
	let mut knots = vec![0, n - 1];
	let mut stack = vec![(0, n - 1)];
	while let Some((p, q)) = stack.pop() {
		let (e, at) = off(p, q);
		if e > tol && at > p {
			knots.push(at);
			stack.push((p, at));
			stack.push((at, q));
		}
	}
	knots.sort_unstable();
	// splitting halves too much: take back what is not needed
	let mut i = 1;
	while i + 1 < knots.len() {
		if off(knots[i - 1], knots[i + 1]).0 <= tol {
			knots.remove(i);
		} else {
			i += 1;
		}
	}
	let worst = knots.windows(2).map(|w| off(w[0], w[1]).0).fold(0.0, f64::max);
	let last = knots.len() - 1;
	let keys = knots
		.iter()
		.enumerate()
		.map(|(j, &i)| {
			let gap = |x: usize, y: usize| (s[y].0 - s[x].0) / 3.0;
			let (l, r) = (if j > 0 { gap(knots[j - 1], i) } else { 1.0 }, if j < last { gap(i, knots[j + 1]) } else { 1.0 });
			let mut key = Keyframe {
				interp: Interp::Bezier,
				left_type: HandleType::Aligned,
				right_type: HandleType::Aligned,
				left_x: -l,
				left_y: -l * slope[i],
				right_x: r,
				right_y: r * slope[i],
				selected: true,
				..Keyframe::new(s[i].0, s[i].1)
			};
			// the outer sides belong to segments that are not touched
			if j == 0 {
				(key.left_x, key.left_y, key.left_type) = (k[0].left_x, k[0].left_y, HandleType::Free);
				key.right_type = HandleType::Free;
			}
			if j == last {
				let o = &k[k.len() - 1];
				(key.right_x, key.right_y, key.right_type, key.interp, key.easing) = (o.right_x, o.right_y, HandleType::Free, o.interp, o.easing);
				key.left_type = HandleType::Free;
			}
			key
		})
		.collect();
	(keys, worst)
}

/// Value beyond the ends as if the curve went on point-symmetrically: ramps keep their slope when they are smoothed.
fn mirrored(c: &FCurve, (a, b): (f64, f64), t: f64) -> f64 {
	if t < a {
		2.0 * raw(c, a) - raw(c, (2.0 * a - t).min(b))
	} else if t > b {
		2.0 * raw(c, b) - raw(c, (2.0 * b - t).max(a))
	} else {
		raw(c, t)
	}
}
/// Bell-shaped average over `sigma` frames.
pub fn gaussian(c: &mut FCurve, picks: &[usize], sigma: f64, factor: f64) {
	let Some(r) = range(c) else { return };
	let sigma = sigma.max(1e-3);
	// a wide bell needs no closer look than a thousand places to each side
	let step = (3.0 * sigma / 1000.0).max(1.0);
	let n = (3.0 * sigma / step).ceil() as i32;
	let w: Vec<(f64, f64)> = (-n..=n).map(|i| (i as f64 * step, (-0.5 * (i as f64 * step / sigma).powi(2)).exp())).collect();
	let sum: f64 = w.iter().map(|w| w.1).sum();
	let new: Vec<f64> = picks.iter().map(|&i| w.iter().map(|(d, g)| g * mirrored(c, r, c.keys[i].frame + d)).sum::<f64>() / sum).collect();
	for (&i, v) in picks.iter().zip(new) {
		c.keys[i].value += (v - c.keys[i].value) * factor;
	}
	update_handles(c);
}
/// Low pass without delay: forwards and backwards through second order sections (Butterworth 1930).
/// `cutoff` and `rate` in the same unit, for example Hz and samples per second.
pub fn low_pass(y: &mut [f64], cutoff: f64, rate: f64, order: u32) {
	let n = y.len();
	if n < 3 || cutoff >= 0.5 * rate {
		return;
	}
	let pairs = order.div_ceil(2).clamp(1, 16);
	let k = (std::f64::consts::PI * cutoff.max(1e-6) / rate).tan();
	// long enough for the filter to forget where it began, and no longer than the data can give
	let pad = ((rate / cutoff.max(1e-6)) * 2.0 * pairs as f64).ceil().min(3e5) as usize;
	let (a, b) = (y[0], y[n - 1]);
	let at = |i: isize| {
		let m = n as isize - 1;
		if i < 0 { 2.0 * a - y[(-i).min(m) as usize] } else if i > m { 2.0 * b - y[(2 * m - i).max(0) as usize] } else { y[i as usize] }
	};
	let mut z: Vec<f64> = (-(pad as isize)..(n + pad) as isize).map(at).collect();
	for _ in 0..2 {
		for p in 0..pairs {
			let q = 1.0 / (2.0 * (std::f64::consts::PI * (2 * p + 1) as f64 / (4 * pairs) as f64).cos());
			let d = 1.0 / (1.0 + k / q + k * k);
			let (b0, a1, a2) = (k * k * d, 2.0 * (k * k - 1.0) * d, (1.0 - k / q + k * k) * d);
			let x0 = z[0];
			let (mut x1, mut x2, mut y1, mut y2) = (x0, x0, x0, x0);
			for v in z.iter_mut() {
				let o = b0 * (*v + 2.0 * x1 + x2) - a1 * y1 - a2 * y2;
				(x2, x1, y2, y1) = (x1, *v, y1, o);
				*v = o;
			}
		}
		z.reverse();
	}
	y.copy_from_slice(&z[pad..pad + n]);
}
/// Butterworth filter over the picked keys; `cutoff` in Hz.
pub fn butterworth(c: &mut FCurve, picks: &[usize], cutoff: f64, order: u32, fps: f64, factor: f64) {
	for (i0, i1) in runs(picks) {
		let (a, b) = (c.keys[i0].frame, c.keys[i1].frame);
		let n = (b - a).round() as usize;
		if n < 3 {
			continue;
		}
		let step = (b - a) / n as f64;
		let mut y: Vec<f64> = (0..=n).map(|i| raw(c, a + i as f64 * step)).collect();
		low_pass(&mut y, cutoff, fps / step, order);
		for k in &mut c.keys[i0..=i1] {
			let x = (k.frame - a) / step;
			let j = (x.floor() as usize).min(n - 1);
			let v = y[j] + (y[j + 1] - y[j]) * (x - j as f64);
			k.value += (v - k.value) * factor;
		}
	}
	update_handles(c);
}
/// Remove keys that say what their neighbours say. Returns how many went.
pub fn clean(c: &mut FCurve, picks: &[usize], threshold: f64) -> usize {
	let n = c.keys.len();
	let mut out: Vec<Keyframe> = Vec::with_capacity(n);
	for (i, k) in c.keys.iter().enumerate() {
		let same = |o: &Keyframe| (o.value - k.value).abs() <= threshold;
		let dull = picks.contains(&i) && out.last().is_some_and(same) && c.keys.get(i + 1).is_none_or(same);
		if !dull {
			out.push(k.clone());
		}
	}
	c.keys = out.into();
	update_handles(c);
	n - c.keys.len()
}

/// Take full turns and gimbal flips out of three Euler curves. `middle` is the axis turned second. Returns how many keys
/// were changed.
pub fn euler_filter(c: [&mut FCurve; 3], middle: usize) -> usize {
	use std::f64::consts::{PI, TAU};
	let near = |v: f64, to: f64| v + ((to - v) / TAU).round() * TAU;
	let same = c[0].keys.len() == c[1].keys.len() && c[1].keys.len() == c[2].keys.len() && (0..c[0].keys.len()).all(|i| (c[0].keys[i].frame - c[1].keys[i].frame).abs() < SAME && (c[0].keys[i].frame - c[2].keys[i].frame).abs() < SAME);
	let mut n = 0;
	if same {
		for i in 1..c[0].keys.len() {
			let last = [0, 1, 2].map(|a| c[a].keys[i - 1].value);
			let now = [0, 1, 2].map(|a| c[a].keys[i].value);
			// the same turn has a second set of angles
			let other = [0, 1, 2].map(|a| if a == middle { PI - now[a] } else { now[a] + PI });
			let fit = |v: [f64; 3]| [0, 1, 2].map(|a| near(v[a], last[a]));
			let far = |v: [f64; 3]| (0..3).map(|a| (v[a] - last[a]).abs()).sum::<f64>();
			let (p, q) = (fit(now), fit(other));
			let best = if far(q) + 1e-6 < far(p) { q } else { p };
			if (0..3).any(|a| (best[a] - now[a]).abs() > 1e-9) {
				n += 1;
			}
			for a in 0..3 {
				c[a].keys[i].value = best[a];
			}
		}
	} else {
		for x in &mut c.into_iter() {
			for i in 1..x.keys.len() {
				let v = near(x.keys[i].value, x.keys[i - 1].value);
				n += (v != x.keys[i].value) as usize;
				x.keys[i].value = v;
			}
			update_handles(x);
		}
		return n;
	}
	for x in c {
		update_handles(x);
	}
	n
}

/// Other times for the picked keys: `f` maps old frames to new ones and must not run backwards. Handles go along.
pub fn retime(c: &mut FCurve, picks: &[usize], f: &dyn Fn(f64) -> f64) -> Vec<usize> {
	if let Some(s) = &mut c.samples {
		s.grid = s.grid.iter().map(|t| f(*t)).collect();
	}
	rework(c, picks, |_, k| {
		let t = f(k.frame);
		(k.left_x, k.right_x) = (f(k.frame + k.left_x) - t, f(k.frame + k.right_x) - t);
		k.frame = t;
	})
}
/// Scale times about `pivot`; a negative factor plays backwards.
pub fn scale_time(c: &mut FCurve, picks: &[usize], pivot: f64, s: f64) -> Vec<usize> {
	if s < 0.0 {
		// the easing of a segment is kept by its first key, which becomes its last
		for (i0, i1) in runs(picks) {
			let e: Vec<_> = c.keys[i0..=i1].iter().map(|k| (k.interp, k.easing, k.back, k.amplitude, k.period)).collect();
			for i in i0 + 1..=i1 {
				let k = &mut c.keys[i];
				(k.interp, k.easing, k.back, k.amplitude, k.period) = e[i - 1 - i0];
				k.easing = match k.easing {
					Easing::EaseIn => Easing::EaseOut,
					Easing::EaseOut => Easing::EaseIn,
					Easing::Auto if matches!(k.interp, Interp::Back | Interp::Bounce | Interp::Elastic) => Easing::EaseIn,
					Easing::Auto if !matches!(k.interp, Interp::Constant | Interp::Linear | Interp::Bezier | Interp::Monotone) => Easing::EaseOut,
					e => e,
				};
			}
		}
		if let Some(x) = &mut c.samples {
			x.grid = x.grid.iter().rev().map(|t| pivot + (t - pivot) * s).collect();
			x.values = x.values.iter().rev().copied().collect();
		}
	} else if let Some(x) = &mut c.samples {
		x.grid = x.grid.iter().map(|t| pivot + (t - pivot) * s).collect();
	}
	rework(c, picks, |_, k| {
		k.frame = pivot + (k.frame - pivot) * s;
		(k.left_x, k.right_x) = (k.left_x * s, k.right_x * s);
		if s < 0.0 {
			std::mem::swap(&mut k.left_type, &mut k.right_type);
			(k.left_x, k.left_y, k.right_x, k.right_y) = (k.right_x, k.right_y, k.left_x, k.left_y);
		}
	})
}
pub fn scale_value(c: &mut FCurve, picks: &[usize], pivot: f64, s: f64) {
	for &i in picks {
		let k = &mut c.keys[i];
		k.value = pivot + (k.value - pivot) * s;
		(k.left_y, k.right_y) = (k.left_y * s, k.right_y * s);
	}
	update_handles(c);
}

/// One slider for a run of keys between two poses.
#[derive(r3d_core::ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Slide {
	/// Between the key before the run (0) and the key after it (1)
	#[default]
	Breakdown,
	/// Towards the key before (-1) or after (1)
	BlendToNeighbor,
	/// Towards the value the property has without animation
	BlendToDefault,
	/// Onto an ease from the key before to the key after; the sign says at which end it is slow
	Ease,
	/// Away from (above 1) or onto (0) the straight line between the neighbours
	PushPull,
	/// Tilt: the end of the run follows the key after (positive) or its start the key before (negative)
	Shear,
	/// Spread about the average: 0 flattens, 1 leaves as is
	ScaleAverage,
	/// Move the whole run so that it joins the neighbour before (-1) or after (1)
	BlendOffset,
	/// Take the values the curve had this many frames earlier or later
	TimeOffset,
}
pub fn slide(c: &mut FCurve, picks: &[usize], op: Slide, f: f64, default: f64) {
	let old = c.clone();
	for (i0, i1) in runs(picks) {
		let pt = |i: usize| (old.keys[i].frame, old.keys[i].value);
		let l = i0.checked_sub(1).map_or(pt(i0), pt);
		let r = if i1 + 1 < old.keys.len() { pt(i1 + 1) } else { pt(i1) };
		let (first, end) = (pt(i0).1, pt(i1).1);
		let mean = (i0..=i1).map(|i| pt(i).1).sum::<f64>() / (i1 - i0 + 1) as f64;
		for i in i0..=i1 {
			let (t, v) = pt(i);
			let u = if r.0 > l.0 { (t - l.0) / (r.0 - l.0) } else { 0.0 };
			let line = l.1 + (r.1 - l.1) * u;
			c.keys[i].value = match op {
				Slide::Breakdown => l.1 + (r.1 - l.1) * f,
				Slide::BlendToNeighbor => v + (if f < 0.0 { l.1 } else { r.1 } - v) * f.abs(),
				Slide::BlendToDefault => v + (default - v) * f,
				Slide::Ease => {
					let p = 1.0 + 4.0 * f.abs();
					let e = if f < 0.0 { 1.0 - (1.0 - u).powf(p) } else { u.powf(p) };
					l.1 + (r.1 - l.1) * e
				}
				Slide::PushPull => line + (v - line) * f,
				Slide::Shear if f < 0.0 => v + (l.1 - first) * -f * (1.0 - u),
				Slide::Shear => v + (r.1 - end) * f * u,
				Slide::ScaleAverage => mean + (v - mean) * f,
				Slide::BlendOffset => v + if f < 0.0 { l.1 - first } else { r.1 - end } * f.abs(),
				Slide::TimeOffset => raw(&old, t - f),
			};
		}
	}
	update_handles(c);
}

/// Make the end meet the start and repeat for ever.
pub fn make_cyclic(c: &mut FCurve, offset: bool) {
	let n = c.keys.len();
	if n > 1 && !offset {
		c.keys[n - 1].value = c.keys[0].value;
	}
	if !c.modifiers.iter().any(|m| m.kind == "cycles") {
		let mode = if offset { "repeat_offset" } else { "repeat" };
		c.modifiers.insert(0, r3d_core::FModifier { name: "Cycles".into(), params: [("before".into(), mode.into()), ("after".into(), mode.into())].into(), ..Default::default() });
	}
	update_handles(c);
	// the slope at the seam: that of the neighbours on both sides
	if n > 2 {
		let k = &c.keys;
		let (a, b) = (&k[1], &k[n - 2]);
		let (dt, dv) = ((a.frame - k[0].frame) + (k[n - 1].frame - b.frame), (a.value - k[0].value) + (k[n - 1].value - b.value));
		let (up, down) = (a.value - k[0].value, k[n - 1].value - b.value);
		let s = if up * down <= 0.0 { 0.0 } else { dv / dt.max(1e-9) };
		let (r, l) = ((a.frame - k[0].frame) / 3.0, (k[n - 1].frame - b.frame) / 3.0);
		if k[0].interp == Interp::Bezier {
			let x = &mut c.keys[0];
			(x.right_x, x.right_y, x.right_type, x.left_type, x.left_x, x.left_y) = (r, r * s, HandleType::Free, HandleType::Free, -l, -l * s);
			let x = &mut c.keys[n - 1];
			(x.left_x, x.left_y, x.left_type, x.right_type, x.right_x, x.right_y) = (-l, -l * s, HandleType::Free, HandleType::Free, r, r * s);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::curve::hash;
	fn sorted(c: &FCurve) {
		assert!(c.keys.windows(2).all(|w| w[1].frame - w[0].frame > SAME), "{:?}", c.keys.iter().map(|k| k.frame).collect::<Vec<_>>());
	}
	fn wavy(n: usize) -> FCurve {
		let mut c = FCurve { keys: (0..n).map(|i| Keyframe::new(i as f64, (i as f64 * 0.13).sin() * 3.0 + (i as f64 * 0.041).cos())).collect(), ..Default::default() };
		update_handles(&mut c);
		c
	}
	fn all(c: &FCurve) -> Vec<usize> {
		(0..c.keys.len()).collect()
	}
	/// Any order of edits leaves the keys sorted and unique.
	#[test]
	fn random_edits_keep_order() {
		let mut n = 0i64;
		let mut r = |a: f64, b: f64| {
			n += 1;
			a + (b - a) * (hash(n) * 0.5 + 0.5)
		};
		for _ in 0..300 {
			let mut c = FCurve::default();
			for _ in 0..12 {
				let f = r(-5.0, 20.0).round();
				insert(&mut c, f, r(-1.0, 1.0), None);
				sorted(&c);
			}
			for _ in 0..8 {
				let picks: Vec<usize> = (0..c.keys.len()).filter(|_| r(0.0, 1.0) > 0.5).collect();
				let d = r(-6.0, 6.0).round();
				match r(0.0, 6.0) as i32 {
					0 => {
						let moved: Vec<f64> = picks.iter().map(|i| c.keys[*i].frame + d).collect();
						let at = rework(&mut c, &picks, |_, k| k.frame += d);
						assert_eq!(moved, at.iter().map(|i| c.keys[*i].frame).collect::<Vec<_>>());
					}
					1 => {
						scale_time(&mut c, &picks, d, r(-2.0, 2.0));
					}
					2 => {
						insert_on(&mut c, d);
					}
					3 => remove(&mut c, &picks),
					4 => slide(&mut c, &picks, Slide::ALL[(r(0.0, 9.0) as usize).min(8)], r(-1.0, 1.0), 0.0),
					_ => {
						decimate(&mut c, &picks, 0.1);
					}
				}
				sorted(&c);
				assert!(c.keys.iter().all(|k| k.value.is_finite() && k.right_x >= 0.0 && k.left_x <= 0.0));
			}
		}
	}
	#[test]
	fn a_key_on_the_curve_keeps_its_shape() {
		let mut c = FCurve { keys: vec![Keyframe::new(0.0, 0.0), Keyframe::new(10.0, 5.0), Keyframe::new(30.0, -2.0)].into(), ..Default::default() };
		update_handles(&mut c);
		(c.keys[1].right_type, c.keys[1].left_type) = (HandleType::Free, HandleType::Free);
		(c.keys[1].right_x, c.keys[1].right_y) = (15.0, 4.0);
		let old = c.clone();
		insert_on(&mut c, 17.0);
		insert_on(&mut c, 4.0);
		assert_eq!(c.keys.len(), 5);
		for i in 0..=300 {
			let t = i as f64 * 0.1;
			assert!((eval(&c, t) - eval(&old, t)).abs() < 1e-7, "{t}");
		}
		trim(&mut c, 6.0, 20.0);
		assert_eq!(range(&c), Some((6.0, 20.0)));
		assert!((6..=20).all(|t| (eval(&c, t as f64) - eval(&old, t as f64)).abs() < 1e-7));
	}
	#[test]
	fn decimate_stays_within_its_bound() {
		let c = wavy(400);
		for tol in [0.001, 0.01, 0.1] {
			let mut d = c.clone();
			let e = decimate(&mut d, &all(&c), tol);
			assert!(e <= tol && d.keys.len() < 130, "{} keys", d.keys.len());
			for k in &c.keys {
				assert!((eval(&d, k.frame) - k.value).abs() <= tol + 1e-9, "{}", k.frame);
			}
		}
		let mut d = c.clone();
		decimate_ratio(&mut d, &all(&c), 0.1);
		assert!(d.keys.len() <= 40 && d.keys.len() > 10, "{}", d.keys.len());
	}
	#[test]
	fn filters_take_noise_and_leave_motion() {
		let clean = wavy(300);
		let mut noisy = clean.clone();
		for (i, k) in noisy.keys.iter_mut().enumerate() {
			k.value += hash(i as i64) * 0.3;
		}
		let err = |c: &FCurve| c.keys.iter().zip(&clean.keys).map(|(a, b)| (a.value - b.value).powi(2)).sum::<f64>().sqrt();
		let before = err(&noisy);
		let (mut g, mut b) = (noisy.clone(), noisy.clone());
		gaussian(&mut g, &all(&noisy), 1.3, 1.0);
		butterworth(&mut b, &all(&noisy), 3.0, 4, 30.0, 1.0);
		assert!(err(&g) < 0.6 * before && err(&b) < 0.55 * before, "{} {} {before}", err(&g), err(&b));
		// a straight ramp passes unchanged, ends included
		let mut l = FCurve { keys: (0..60).map(|i| Keyframe::with(i as f64, i as f64 * 0.5, Interp::Linear)).collect(), ..Default::default() };
		let a = all(&l);
		gaussian(&mut l, &a, 3.0, 1.0);
		butterworth(&mut l, &a, 2.0, 4, 30.0, 1.0);
		assert!(l.keys.iter().all(|k| (k.value - k.frame * 0.5).abs() < 1e-3), "{:?}", l.keys.iter().map(|k| k.value - k.frame * 0.5).fold(0.0, |a: f64, b| a.max(b.abs())));
		// half power at the cutoff, twice (forwards and backwards)
		let mut s: Vec<f64> = (0..4000).map(|i| (std::f64::consts::TAU * 5.0 * i as f64 / 100.0).sin()).collect();
		low_pass(&mut s, 5.0, 100.0, 4);
		let peak = s[1000..3000].iter().fold(0.0, |a: f64, b| a.max(b.abs()));
		assert!((peak - 0.5).abs() < 0.01, "{peak}");
	}
	#[test]
	fn euler_flips_go() {
		use r3d_core::glam::{Mat3, Vec3};
		use r3d_core::{RotationMode, euler_mat, mat_euler};
		for (mode, middle) in [(RotationMode::Xyz, 1), (RotationMode::Zxy, 0), (RotationMode::Yzx, 2)] {
			let m: Vec<Mat3> = (0..90).map(|i| Mat3::from_axis_angle(Vec3::new(0.4, 0.5, 0.6).normalize(), i as f32 * 0.14)).collect();
			let e: Vec<Vec3> = m.iter().map(|m| mat_euler(*m, mode)).collect();
			let mk = |a: usize| FCurve { keys: e.iter().enumerate().map(|(i, e)| Keyframe::with(i as f64, e[a] as f64, Interp::Linear)).collect(), ..Default::default() };
			let mut c = [mk(0), mk(1), mk(2)];
			let [x, y, z] = &mut c;
			assert!(euler_filter([x, y, z], middle) > 0);
			for i in 0..90 {
				let v = Vec3::new(c[0].keys[i].value as f32, c[1].keys[i].value as f32, c[2].keys[i].value as f32);
				assert!(euler_mat(v, mode).abs_diff_eq(m[i], 1e-4));
			}
			assert!((0..3).all(|a| c[a].keys.windows(2).all(|w| (w[0].value - w[1].value).abs() < 1.6)), "{mode:?}");
		}
	}
	#[test]
	fn backwards_twice_is_forwards() {
		let mut c = FCurve { keys: vec![Keyframe::with(0.0, 0.0, Interp::Quad), Keyframe::with(10.0, 5.0, Interp::Bounce), Keyframe::with(30.0, -2.0, Interp::Bezier), Keyframe::with(40.0, 1.0, Interp::Bezier)].into(), ..Default::default() };
		update_handles(&mut c);
		let old = c.clone();
		let a = all(&c);
		scale_time(&mut c, &a, 20.0, -1.0);
		for i in 0..=80 {
			let t = i as f64 * 0.5;
			assert!((eval(&c, 40.0 - t) - eval(&old, t)).abs() < 1e-6, "{t}: {} {}", eval(&c, 40.0 - t), eval(&old, t));
		}
	}
	#[test]
	fn cyclic_seam_is_smooth() {
		let mut c = FCurve { keys: vec![Keyframe::new(1.0, 0.0), Keyframe::new(8.0, 3.0), Keyframe::new(20.0, -2.0), Keyframe::new(25.0, 0.1)].into(), ..Default::default() };
		make_cyclic(&mut c, false);
		let v = |t: f64| eval(&c, t);
		assert!((v(1.0) - v(25.0)).abs() < 1e-9 && (v(5.0) - v(29.0)).abs() < 1e-9);
		let (l, r) = ((v(25.0) - v(24.99)) / 0.01, (v(25.01) - v(25.0)) / 0.01);
		assert!((l - r).abs() < 0.02, "{l} {r}");
	}
}
