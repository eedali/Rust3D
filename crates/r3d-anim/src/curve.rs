//! Value of an F-curve at any time.
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::{CurveSpace, Easing, Extrapolation, FCurve, FModifier, HandleType, Interp, Keyframe, Samples, Value};
use std::f64::consts::{PI, TAU};

/// Linear between samples, held at the ends.
pub fn sample(s: &Samples, t: f64) -> f64 {
	let (g, v) = (&s.grid[..], &s.values[..]);
	let n = g.len().min(v.len());
	if n == 0 {
		return 0.0;
	}
	if t <= g[0] {
		return v[0];
	}
	if t >= g[n - 1] {
		return v[n - 1];
	}
	let hi = g[..n].partition_point(|x| *x <= t);
	let u = (t - g[hi - 1]) / (g[hi] - g[hi - 1]);
	v[hi - 1] + (v[hi] - v[hi - 1]) * u
}

pub fn eval(c: &FCurve, t: f64) -> f64 {
	if c.modifiers.iter().all(|m| m.mute) {
		return raw(c, t);
	}
	// the last modifier sees real time, the ones before it the time it hands down
	let mut times = vec![t; c.modifiers.len()];
	let mut at = t;
	for (i, m) in c.modifiers.iter().enumerate().rev() {
		times[i] = at;
		if !m.mute {
			at = warp(c, m, at);
		}
	}
	let mut v = raw(c, at);
	for (m, t) in c.modifiers.iter().zip(&times).filter(|m| !m.0.mute) {
		v = shape(c, m, *t, v);
	}
	v
}

/// First and last frame of a curve.
pub fn range(c: &FCurve) -> Option<(f64, f64)> {
	match &c.samples {
		Some(s) if !s.grid.is_empty() => Some((s.grid[0], s.grid[s.grid.len() - 1])),
		_ => Some((c.keys.first()?.frame, c.keys.last()?.frame)),
	}
}

/// Value without modifiers.
pub fn raw(c: &FCurve, t: f64) -> f64 {
	if let Some(s) = &c.samples {
		return sample(s, t);
	}
	let k = &c.keys[..];
	let n = k.len();
	if n == 0 {
		return 0.0;
	}
	let mono = n > 1 && k[0].interp == Interp::Monotone;
	if n == 1 || ((t <= k[0].frame || t >= k[n - 1].frame) && c.extrapolation == Extrapolation::Constant) {
		return if n == 1 || t <= k[0].frame { k[0].value } else { k[n - 1].value };
	}
	if t < k[0].frame || t > k[n - 1].frame {
		let (a, slope) = if t < k[0].frame {
			let s = if mono { monotone_slope(c, 0) } else { edge_slope(&k[0], &k[1], true) };
			(&k[0], s)
		} else {
			let s = if mono { monotone_slope(c, n - 1) } else { edge_slope(&k[n - 2], &k[n - 1], false) };
			(&k[n - 1], s)
		};
		return a.value + slope * (t - a.frame);
	}
	let i = k.partition_point(|x| x.frame <= t).clamp(1, n - 1) - 1;
	let (a, b) = (&k[i], &k[i + 1]);
	let h = b.frame - a.frame;
	if h <= 0.0 {
		return b.value;
	}
	let s = (t - a.frame) / h;
	if a.interp == Interp::Monotone {
		let log = c.space == CurveSpace::Log;
		let y = |v: f64| if log { v.max(1e-300).ln() } else { v };
		let (m0, m1) = (monotone_slope(c, i), monotone_slope(c, i + 1));
		let (y0, y1) = (y(a.value), y(b.value));
		let (h00, h10) = ((1.0 + 2.0 * s) * (1.0 - s).powi(2), s * (1.0 - s).powi(2));
		let (h01, h11) = (s * s * (3.0 - 2.0 * s), s * s * (s - 1.0));
		let v = h00 * y0 + h10 * h * m0 + h01 * y1 + h11 * h * m1;
		return if log { v.exp() } else { v };
	}
	if a.interp == Interp::Bezier {
		return bezier(a, b, t);
	}
	let e = ease(a, s, h, b.value - a.value);
	if c.space == CurveSpace::Log && a.value > 0.0 && b.value > 0.0 {
		return (a.value.ln() + (b.value.ln() - a.value.ln()) * e).exp();
	}
	a.value + (b.value - a.value) * e
}

fn edge_slope(a: &Keyframe, b: &Keyframe, start: bool) -> f64 {
	match a.interp {
		Interp::Constant => 0.0,
		Interp::Bezier => {
			let (x, y) = if start { (a.right_x, a.right_y) } else { (b.left_x, b.left_y) };
			if x.abs() > 1e-9 { y / x } else { 0.0 }
		}
		_ => (b.value - a.value) / (b.frame - a.frame).max(1e-9),
	}
}

/// Slope of a monotone curve at key i: the harmonic mean of its neighbours, so it never overshoots.
fn monotone_slope(c: &FCurve, i: usize) -> f64 {
	let k = &c.keys;
	let log = c.space == CurveSpace::Log;
	let y = |v: f64| if log { v.max(1e-300).ln() } else { v };
	let d = |j: usize| (y(k[j + 1].value) - y(k[j].value)) / (k[j + 1].frame - k[j].frame);
	let n = k.len();
	if i == 0 {
		return d(0) * c.ease_start as f64;
	}
	if i == n - 1 {
		return d(n - 2) * c.ease_end as f64;
	}
	let (a, b) = (d(i - 1), d(i));
	if a * b <= 0.0 { 0.0 } else { 2.0 * a * b / (a + b) }
}

/// Handles of a segment, shortened where they would fold time: x1, y1, x2, y2.
pub(crate) fn handles(a: &Keyframe, b: &Keyframe) -> [f64; 4] {
	let h = b.frame - a.frame;
	let (mut x1, mut y1, mut x2, mut y2) = (a.right_x.max(0.0), a.right_y, b.left_x.min(0.0), b.left_y);
	// a handle that reaches over the other key would fold time
	if x1 > h {
		(x1, y1) = (h, y1 * h / x1);
	}
	if -x2 > h {
		(x2, y2) = (-h, y2 * h / -x2);
	}
	[x1, y1, x2, y2]
}
fn bezier(a: &Keyframe, b: &Keyframe, t: f64) -> f64 {
	let [_, y1, _, y2] = handles(a, b);
	bez(a.value, a.value + y1, b.value + y2, b.value, bezier_u(a, b, t))
}
fn bez(p0: f64, p1: f64, p2: f64, p3: f64, u: f64) -> f64 {
	let v = 1.0 - u;
	v * v * v * p0 + 3.0 * v * v * u * p1 + 3.0 * v * u * u * p2 + u * u * u * p3
}
/// Parameter of a Bezier segment at a frame.
pub(crate) fn bezier_u(a: &Keyframe, b: &Keyframe, t: f64) -> f64 {
	let h = b.frame - a.frame;
	let [x1, _, x2, _] = handles(a, b);
	let (p0, p1, p2, p3) = (0.0, x1, h + x2, h);
	let x = t - a.frame;
	let (mut lo, mut hi, mut u) = (0.0, 1.0, x / h);
	for _ in 0..32 {
		let f = bez(p0, p1, p2, p3, u) - x;
		if f.abs() < 1e-10 * h.max(1.0) {
			break;
		}
		if f > 0.0 { hi = u } else { lo = u }
		let v = 1.0 - u;
		let d = 3.0 * v * v * (p1 - p0) + 6.0 * v * u * (p2 - p1) + 3.0 * u * u * (p3 - p2);
		let next = u - f / d;
		u = if d.abs() > 1e-12 && next > lo && next < hi { next } else { 0.5 * (lo + hi) };
	}
	u
}

fn ease(k: &Keyframe, s: f64, dur: f64, change: f64) -> f64 {
	match k.interp {
		Interp::Constant => return if s >= 1.0 { 1.0 } else { 0.0 },
		Interp::Linear | Interp::Bezier | Interp::Monotone => return s,
		Interp::Elastic => return elastic(k, s, dur, change),
		_ => {}
	}
	let f_in = |s: f64| match k.interp {
		Interp::Sine => 1.0 - (s * PI / 2.0).cos(),
		Interp::Quad => s * s,
		Interp::Cubic => s.powi(3),
		Interp::Quart => s.powi(4),
		Interp::Quint => s.powi(5),
		Interp::Expo if s <= 0.0 => 0.0,
		Interp::Expo => ((10.0 * (s - 1.0)).exp2() - 1.0 / 1024.0) / (1.0 - 1.0 / 1024.0),
		Interp::Circ => 1.0 - (1.0 - s * s).max(0.0).sqrt(),
		Interp::Back => {
			// both halves of an ease in and out swing further
			let b = k.back as f64 * if k.easing == Easing::EaseInOut { 1.525 } else { 1.0 };
			s * s * ((b + 1.0) * s - b)
		}
		Interp::Bounce => 1.0 - bounce(1.0 - s),
		_ => s,
	};
	// springy curves look right leaving, the others arriving
	let auto = if matches!(k.interp, Interp::Back | Interp::Bounce) { Easing::EaseOut } else { Easing::EaseIn };
	match if k.easing == Easing::Auto { auto } else { k.easing } {
		Easing::EaseOut => 1.0 - f_in(1.0 - s),
		Easing::EaseInOut => {
			if s < 0.5 {
				0.5 * f_in(2.0 * s)
			} else {
				1.0 - 0.5 * f_in(2.0 - 2.0 * s)
			}
		}
		_ => f_in(s),
	}
}
/// A spring that swings `amplitude` far with `period` frames; without an amplitude it swings as far as the values are apart.
fn elastic(k: &Keyframe, s: f64, dur: f64, change: f64) -> f64 {
	if s <= 0.0 || s >= 1.0 || change == 0.0 {
		return s;
	}
	let both = k.easing == Easing::EaseInOut;
	let p = if k.period > 0.0 { k.period as f64 } else { dur * if both { 0.45 } else { 0.3 } };
	let a = if k.amplitude > 0.0 { k.amplitude as f64 / change.abs() } else { 1.0 };
	// swing at a time from the lively end
	let side = change.signum();
	let swing = |t: f64| {
		if a > 1.0 {
			return -a * side * (t * TAU / p + side * (1.0 / a).asin()).sin();
		}
		// too small to start at the other value: grows small within a quarter of a swing
		let f = 1.0 + (a - 1.0) * (t / (p * 0.25)).min(1.0);
		-f * (t * TAU / p).cos()
	};
	let fall = |s: f64| (-10.0 * s).exp2();
	match k.easing {
		Easing::EaseIn => -fall(1.0 - s) * swing((1.0 - s) * dur),
		Easing::EaseInOut => {
			let u = 2.0 * s - 1.0;
			let y = 0.5 * fall(u.abs()) * swing(u.abs() * dur);
			if u < 0.0 { -y } else { 1.0 + y }
		}
		_ => 1.0 + fall(s) * swing(s * dur),
	}
}
fn bounce(s: f64) -> f64 {
	let (n, d) = (7.5625, 2.75);
	if s < 1.0 / d {
		n * s * s
	} else if s < 2.0 / d {
		n * (s - 1.5 / d).powi(2) + 0.75
	} else if s < 2.5 / d {
		n * (s - 2.25 / d).powi(2) + 0.9375
	} else {
		n * (s - 2.625 / d).powi(2) + 0.984375
	}
}

fn p(m: &FModifier, n: &str, d: f64) -> f64 {
	m.params.get(n).and_then(|v| v.as_f64()).unwrap_or(d)
}
fn flag(m: &FModifier, n: &str, d: bool) -> bool {
	m.params.get(n).and_then(|v| v.as_bool()).unwrap_or(d)
}
fn word<'a>(m: &'a FModifier, n: &str) -> &'a str {
	m.params.get(n).and_then(|v| v.as_str()).unwrap_or("")
}
/// Share of a modifier at `t`: its influence, its frame range and the ramps at both ends of that.
fn share(m: &FModifier, t: f64) -> f64 {
	let w = m.influence as f64;
	if !flag(m, "use_range", false) {
		return w;
	}
	let (a, b) = (p(m, "start", 0.0), p(m, "end", 0.0));
	if t < a || t > b {
		return 0.0;
	}
	let (i, o) = (p(m, "blend_in", 0.0), p(m, "blend_out", 0.0));
	let up = if i > 0.0 { ((t - a) / i).min(1.0) } else { 1.0 };
	let down = if o > 0.0 { ((b - t) / o).min(1.0) } else { 1.0 };
	w * up * down
}
/// Limit given and switched on; files from before the switches have only the number.
fn limit(m: &FModifier, n: &str) -> Option<f64> {
	let v = m.params.get(n)?.as_f64()?;
	flag(m, &format!("use_{n}"), true).then_some(v)
}
/// Modifiers that change where the curve is read.
fn warp(c: &FCurve, m: &FModifier, t: f64) -> f64 {
	let w = share(m, t);
	if w <= 0.0 {
		return t;
	}
	let to = match m.kind.as_str() {
		"cycles" => {
			let Some((a, b)) = range(c) else { return t };
			let Some((k, mode)) = cycle(m, a, b, t) else { return t };
			let r = t - a - k * (b - a);
			a + if mode == "mirror" && (k as i64) % 2 != 0 { b - a - r } else { r }
		}
		"stepped" => {
			let s = p(m, "step", 2.0).max(1e-6);
			((t - p(m, "offset", 0.0)) / s).floor() * s + p(m, "offset", 0.0)
		}
		"limits" => {
			let lo = limit(m, "min_frame").unwrap_or(f64::MIN);
			t.max(lo).min(limit(m, "max_frame").unwrap_or(f64::MAX).max(lo))
		}
		_ => t,
	};
	// half an influence goes half of the way in time
	if w >= 1.0 { to } else { t + (to - t) * w }
}
/// Number of the cycle at `t`, if the modifier repeats there: 0 = the keys themselves.
fn cycle(m: &FModifier, a: f64, b: f64, t: f64) -> Option<(f64, &str)> {
	let len = b - a;
	if len <= 0.0 || (t >= a && t <= b) {
		return None;
	}
	let k = ((t - a) / len).floor();
	let (mode, lim) = if t < a { ("before", "cycles_before") } else { ("after", "cycles_after") };
	let mode = match word(m, mode) {
		"" => "repeat",
		w => w,
	};
	let (far, lim) = (if t < a { (a - t) / len } else { (t - b) / len }, p(m, lim, 0.0));
	(mode != "none" && (lim <= 0.0 || far <= lim)).then_some((k, mode))
}
/// Modifiers that change the value.
fn shape(c: &FCurve, m: &FModifier, t: f64, v: f64) -> f64 {
	let w = share(m, t);
	if w <= 0.0 {
		return v;
	}
	let out = match m.kind.as_str() {
		"cycles" => {
			let Some((a, b)) = range(c) else { return v };
			match cycle(m, a, b, t) {
				Some((k, "repeat_offset")) => v + k * (raw(c, b) - raw(c, a)),
				_ => v,
			}
		}
		"noise" => {
			let x = (t + p(m, "offset", 0.0)) / p(m, "scale", 10.0).max(1e-6) + p(m, "phase", 1.0) * 101.7;
			let (mut a, mut f, mut s) = (1.0, 1.0, 0.0);
			let (rough, lac) = (p(m, "roughness", 0.5), p(m, "lacunarity", 2.0));
			for _ in 0..=(p(m, "depth", 0.0) as i32).clamp(0, 8) {
				s += a * noise(x * f);
				a *= rough;
				f *= lac;
			}
			let n = s * p(m, "strength", 1.0);
			match word(m, "blend") {
				"multiply" => v * (1.0 + n),
				"subtract" => v - n,
				"replace" => n,
				_ => v + n,
			}
		}
		"sine" => v + p(m, "amplitude", 1.0) * (TAU * t / p(m, "period", 30.0).max(1e-6) + p(m, "phase", 0.0)).sin(),
		"generator" => {
			let g = match m.params.get("coefficients") {
				Some(Value::List(l)) if !l.is_empty() => l.iter().rev().fold(0.0, |s, c| s * t + c.as_f64().unwrap_or(0.0)),
				_ => p(m, "c0", 0.0) + t * (p(m, "c1", 1.0) + t * (p(m, "c2", 0.0) + t * p(m, "c3", 0.0))),
			};
			if flag(m, "additive", true) { v + g } else { g }
		}
		"function" => {
			let x = p(m, "phase_multiplier", 1.0) * t + p(m, "phase_offset", 0.0);
			let g = match word(m, "function") {
				"cos" => x.cos(),
				"tan" => x.tan(),
				"sqrt" => x.max(0.0).sqrt(),
				"ln" => x.max(1e-300).ln(),
				"sinc" if x.abs() < 1e-9 => 1.0,
				"sinc" => (PI * x).sin() / (PI * x),
				_ => x.sin(),
			};
			let g = p(m, "amplitude", 1.0) * g + p(m, "value_offset", 0.0);
			if flag(m, "additive", true) { v + g } else { g }
		}
		"envelope" => {
			// the band reference + min..max is carried to the band given by the control points
			let (lo, hi) = (p(m, "reference", 0.0) + p(m, "min", -1.0), p(m, "reference", 0.0) + p(m, "max", 1.0));
			let Some(Value::List(l)) = m.params.get("points") else { return v };
			let pt = |x: &Value| match x {
				Value::Vec3(q) => (q.x as f64, q.y as f64, q.z as f64),
				Value::List(q) => (q.first().and_then(Value::as_f64).unwrap_or(0.0), q.get(1).and_then(Value::as_f64).unwrap_or(lo), q.get(2).and_then(Value::as_f64).unwrap_or(hi)),
				_ => (0.0, lo, hi),
			};
			let i = l.partition_point(|x| pt(x).0 <= t);
			let (a, b) = match (i.checked_sub(1).and_then(|i| l.get(i)), l.get(i)) {
				(Some(a), Some(b)) => {
					let (a, b) = (pt(a), pt(b));
					let u = (t - a.0) / (b.0 - a.0).max(1e-9);
					(a.1 + (b.1 - a.1) * u, a.2 + (b.2 - a.2) * u)
				}
				(Some(a), None) | (None, Some(a)) => (pt(a).1, pt(a).2),
				_ => return v,
			};
			if hi - lo > 1e-12 { a + (v - lo) / (hi - lo) * (b - a) } else { v }
		}
		"limits" => {
			let lo = limit(m, "min").unwrap_or(f64::MIN);
			v.max(lo).min(limit(m, "max").unwrap_or(f64::MAX).max(lo))
		}
		_ => v,
	};
	v + (out - v) * w
}
/// Definitions of the curve modifiers. Safe to call more than once.
pub fn register_defs() {
	let common = |d: Def| {
		d.props([
			PropDef::new("use_range", false).desc("Work only between two frames"),
			PropDef::new("start", 1.0).unit("time").show_if("use_range=true"),
			PropDef::new("end", 100.0).unit("time").show_if("use_range=true"),
			PropDef::new("blend_in", 0.0).min(0.0).desc("Frames to fade in after the start").show_if("use_range=true"),
			PropDef::new("blend_out", 0.0).min(0.0).desc("Frames to fade out before the end").show_if("use_range=true"),
		])
	};
	let cyc = ["repeat", "repeat_offset", "mirror", "none"];
	for d in [
		Def::new("cycles", "Cycles", "curve").desc("Repeats the keys before the first and after the last one").props([
			PropDef::choice("before", &cyc),
			PropDef::new("cycles_before", 0.0).min(0.0).desc("0 = without end"),
			PropDef::choice("after", &cyc),
			PropDef::new("cycles_after", 0.0).min(0.0).desc("0 = without end"),
		]),
		Def::new("noise", "Noise", "curve").desc("Adds a random wobble").props([
			PropDef::choice("blend", &["add", "subtract", "multiply", "replace"]),
			PropDef::new("scale", 10.0).min(1e-6).desc("Frames per bump"),
			PropDef::new("strength", 1.0),
			PropDef::new("offset", 0.0).desc("Shift in frames"),
			PropDef::new("phase", 1.0).desc("Another value gives another wobble"),
			PropDef::new("depth", 0i64).range(0.0, 8.0).desc("Layers of finer detail"),
			PropDef::new("lacunarity", 2.0).min(1.0),
			PropDef::new("roughness", 0.5).range(0.0, 1.0),
		]),
		Def::new("generator", "Generator", "curve").desc("A polynomial of the frame: c0 + c1 t + c2 t^2 + c3 t^3").props([
			PropDef::new("additive", true).desc("Add to the curve instead of replacing it"),
			PropDef::new("c0", 0.0),
			PropDef::new("c1", 1.0),
			PropDef::new("c2", 0.0),
			PropDef::new("c3", 0.0),
			PropDef::new("coefficients", Value::List(Vec::new())).desc("Any number of coefficients, lowest power first; empty = c0 to c3"),
		]),
		Def::new("function", "Built-in Function", "curve").desc("amplitude * f(phase_multiplier * t + phase_offset) + value_offset").props([
			PropDef::choice("function", &["sin", "cos", "tan", "sqrt", "ln", "sinc"]),
			PropDef::new("amplitude", 1.0),
			PropDef::new("phase_multiplier", 1.0),
			PropDef::new("phase_offset", 0.0),
			PropDef::new("value_offset", 0.0),
			PropDef::new("additive", true),
		]),
		Def::new("sine", "Sine", "curve").desc("Adds a sine wave with a period in frames").props([PropDef::new("amplitude", 1.0), PropDef::new("period", 30.0).min(1e-6), PropDef::new("phase", 0.0).unit("angle")]),
		Def::new("envelope", "Envelope", "curve").desc("Bends the band between min and max so that it follows control points").props([
			PropDef::new("reference", 0.0),
			PropDef::new("min", -1.0).desc("Lower edge of the band, from the reference"),
			PropDef::new("max", 1.0).desc("Upper edge of the band, from the reference"),
			PropDef::new("points", Value::List(Vec::new())).desc("List of [frame, lower, upper], sorted by frame"),
		]),
		Def::new("limits", "Limits", "curve").desc("Keeps value and frame inside limits").props([
			PropDef::new("use_min", false),
			PropDef::new("min", 0.0),
			PropDef::new("use_max", false),
			PropDef::new("max", 1.0),
			PropDef::new("use_min_frame", false),
			PropDef::new("min_frame", 1.0),
			PropDef::new("use_max_frame", false),
			PropDef::new("max_frame", 100.0),
		]),
		Def::new("stepped", "Stepped", "curve").desc("Holds the value for several frames at a time").props([PropDef::new("step", 2.0).min(1e-6), PropDef::new("offset", 0.0)]),
	] {
		defs::register(DefKind::FModifier, common(d));
	}
}
/// Random number in -1..1 that belongs to `i`.
pub fn hash(i: i64) -> f64 {
	let mut x = i as u64 ^ 0x9e37_79b9_7f4a_7c15;
	x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
	((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}
/// Smooth random curve in -1..1 with a new value at every whole number.
pub fn noise(x: f64) -> f64 {
	let i = x.floor();
	let f = x - i;
	let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
	hash(i as i64) * (1.0 - u) + hash(i as i64 + 1) * u
}

/// Middle and half the height of a curve: what makes curves of any size fill the same band.
pub fn span(c: &FCurve) -> (f64, f64) {
	let f = |(a, b): (f64, f64), v: f64| (a.min(v), b.max(v));
	let e = (f64::MAX, f64::MIN);
	let (a, b) = match &c.samples {
		Some(s) => s.values.iter().copied().fold(e, f),
		None => c.keys.iter().map(|k| k.value).fold(e, f),
	};
	if a > b { (0.0, 1.0) } else { ((a + b) * 0.5, if b - a > 1e-9 { (b - a) * 0.5 } else { 1.0 }) }
}
/// Recompute the automatic handles after keys moved. Keys are sorted first.
pub fn update_handles(c: &mut FCurve) {
	c.keys.sort_by(|a, b| a.frame.total_cmp(&b.frame));
	let k: Vec<(f64, f64)> = c.keys.iter().map(|k| (k.frame, k.value)).collect();
	let n = k.len();
	for i in 0..n {
		let prev = (i > 0).then(|| (k[i].0 - k[i - 1].0, k[i].1 - k[i - 1].1));
		let next = (i + 1 < n).then(|| (k[i + 1].0 - k[i].0, k[i + 1].1 - k[i].1));
		let (dl, dr) = (prev.map(|p| p.0).or(next.map(|p| p.0)).unwrap_or(3.0), next.map(|p| p.0).or(prev.map(|p| p.0)).unwrap_or(3.0));
		let slope = |clamped: bool| match (prev, next) {
			(Some(a), Some(b)) => {
				if clamped && a.1 * b.1 <= 0.0 {
					return 0.0;
				}
				let s = (a.1 + b.1) / (a.0 + b.0).max(1e-9);
				// a third of the way out, a handle must not pass the neighbour's value
				if clamped { s.signum() * s.abs().min(3.0 * (a.1 / a.0.max(1e-9)).abs()).min(3.0 * (b.1 / b.0.max(1e-9)).abs()) } else { s }
			}
			_ if clamped => 0.0,
			(Some(a), None) | (None, Some(a)) => a.1 / a.0.max(1e-9),
			_ => 0.0,
		};
		let key = &mut c.keys[i];
		let side = |t: HandleType, d: f64, seg: Option<(f64, f64)>, sign: f64| match t {
			HandleType::Auto | HandleType::AutoClamped => Some((sign * d / 3.0, sign * d / 3.0 * slope(t == HandleType::AutoClamped))),
			HandleType::Vector => Some(seg.map_or((sign * d / 3.0, 0.0), |s| (sign * s.0 / 3.0, sign * s.1 / 3.0))),
			_ => None,
		};
		if let Some(h) = side(key.left_type, dl, prev, -1.0) {
			(key.left_x, key.left_y) = h;
		}
		if let Some(h) = side(key.right_type, dr, next, 1.0) {
			(key.right_x, key.right_y) = h;
		}
		// an aligned handle beside an automatic one takes its direction and keeps its length
		let auto = |t| matches!(t, HandleType::Auto | HandleType::AutoClamped | HandleType::Vector);
		if key.left_type == HandleType::Aligned && auto(key.right_type) && key.right_x.abs() > 1e-9 {
			key.left_y = key.left_x * key.right_y / key.right_x;
		}
		if key.right_type == HandleType::Aligned && auto(key.left_type) && key.left_x.abs() > 1e-9 {
			key.right_y = key.right_x * key.left_y / key.left_x;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn curve(k: &[(f64, f64)], i: Interp) -> FCurve {
		let mut c = FCurve { keys: k.iter().map(|k| Keyframe::with(k.0, k.1, i)).collect(), ..Default::default() };
		update_handles(&mut c);
		c
	}
	#[test]
	fn passes_through_keys_without_overshoot() {
		use Interp::*;
		let k = [(1.0, 0.0), (10.0, 5.0), (20.0, 5.0), (31.0, -2.0)];
		for i in [Constant, Linear, Bezier, Monotone, Sine, Quad, Cubic, Quart, Quint, Expo, Circ, Back, Bounce, Elastic] {
			let c = curve(&k, i);
			for (f, v) in k {
				assert!((eval(&c, f) - v).abs() < 1e-6, "{i:?} at {f}: {}", eval(&c, f));
			}
			if matches!(i, Bezier | Monotone | Linear | Sine | Cubic) {
				for s in 0..300 {
					let v = eval(&c, s as f64 * 0.1);
					assert!((-2.0 - 1e-6..=5.0 + 1e-6).contains(&v), "{i:?} overshoots: {v}");
				}
			}
		}
	}
	#[test]
	fn log_space_zooms_evenly() {
		let mut c = curve(&[(0.0, 1.0), (10.0, 100.0)], Interp::Linear);
		c.space = CurveSpace::Log;
		assert!((eval(&c, 5.0) - 10.0).abs() < 1e-9);
	}
	#[test]
	fn cycles_and_samples() {
		let mut c = curve(&[(0.0, 0.0), (10.0, 1.0)], Interp::Linear);
		c.modifiers.push(FModifier { params: [("after".into(), "repeat_offset".into()), ("before".into(), "mirror".into())].into(), ..Default::default() });
		assert!((eval(&c, 25.0) - 2.5).abs() < 1e-9);
		assert!((eval(&c, -2.0) - 0.2).abs() < 1e-9);
		let s = FCurve { samples: Some(Samples { grid: vec![0.0, 0.5, 2.0].into(), values: vec![1.0, 2.0, 5.0].into() }), ..Default::default() };
		assert_eq!([eval(&s, -1.0), eval(&s, 0.25), eval(&s, 1.25), eval(&s, 9.0)], [1.0, 1.5, 3.5, 5.0]);
	}
	#[test]
	fn modifiers_of_curves() {
		let with = |kind: &str, p: &[(&str, Value)]| {
			let mut c = curve(&[(0.0, 0.0), (10.0, 10.0)], Interp::Linear);
			c.modifiers.push(FModifier { kind: kind.into(), params: p.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), ..Default::default() });
			c
		};
		let f = Value::Float;
		let near = |c: &FCurve, t: f64, want: f64| assert!((eval(c, t) - want).abs() < 1e-9, "{} at {t}: {} is not {want}", c.modifiers[0].kind, eval(c, t));
		near(&with("generator", &[("additive", false.into()), ("c0", f(1.0)), ("c1", f(2.0)), ("c2", f(3.0)), ("c3", f(1.0))]), 2.0, 1.0 + 4.0 + 12.0 + 8.0);
		near(&with("generator", &[("additive", false.into()), ("coefficients", Value::List(vec![f(1.0), f(0.0), f(0.0), f(0.0), f(2.0)]))]), 2.0, 33.0);
		near(&with("function", &[("function", "cos".into()), ("amplitude", f(3.0)), ("phase_offset", f(-4.0))]), 4.0, 7.0);
		near(&with("limits", &[("use_max", true.into()), ("max", f(6.0)), ("use_min", false.into()), ("min", f(3.0))]), 8.0, 6.0);
		near(&with("limits", &[("use_max", true.into()), ("max", f(6.0)), ("use_min", false.into()), ("min", f(3.0))]), 1.0, 1.0);
		near(&with("limits", &[("use_max_frame", true.into()), ("max_frame", f(4.0))]), 8.0, 4.0);
		near(&with("stepped", &[("step", f(3.0)), ("offset", f(1.0))]), 6.5, 4.0);
		let env = Value::List(vec![Value::List(vec![f(0.0), f(0.0), f(1.0)]), Value::List(vec![f(10.0), f(0.0), f(2.0)])]);
		near(&with("envelope", &[("min", f(0.0)), ("max", f(10.0)), ("points", env)]), 5.0, 0.75);
		// ramps of the frame range
		near(&with("function", &[("function", "sin".into()), ("amplitude", f(0.0)), ("value_offset", f(4.0)), ("use_range", true.into()), ("start", f(2.0)), ("end", f(8.0)), ("blend_in", f(2.0))]), 3.0, 5.0);
		register_defs();
		for d in defs::list(DefKind::FModifier) {
			let mut c = with(&d.id, &[]);
			c.modifiers[0].params = d.defaults();
			assert!((0..400).all(|t| eval(&c, t as f64 * 0.1 - 10.0).is_finite()), "{}", d.id);
		}
	}
}
