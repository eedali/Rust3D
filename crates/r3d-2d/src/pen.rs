//! From the pen to a stroke: brushes, stabiliser, pressure. The pen of the window and agents come through here.
use crate::geo::{self, Path};
use r3d_core::defs::{Def, PropDef};
use r3d_core::glam::{Vec2, Vec3};
use r3d_core::{CapStyle, PropMap, Stroke};

/// Drawing brushes; ids start with `draw_`.
pub fn definitions() -> Vec<Def> {
	#[derive(Clone, Copy)]
	struct B {
		width: f64,
		hardness: f64,
		opacity: f64,
		size: f64,
		alpha: f64,
		streamline: f64,
		smooth: f64,
		taper: f64,
		jitter: f64,
		nib: f64,
		curve: bool,
		cap: &'static str,
	}
	let pen = B { width: 0.02, hardness: 1.0, opacity: 1.0, size: 0.0, alpha: 0.0, streamline: 0.35, smooth: 0.3, taper: 0.0, jitter: 0.0, nib: 1.0, curve: false, cap: "round" };
	let list = [
		("draw_pen", "Pen", "Even line", pen),
		("draw_ink", "Ink", "Line that swells with the pressure and ends in points", B { width: 0.03, size: 0.9, taper: 0.15, ..pen }),
		("draw_pencil", "Pencil", "Thin, soft, a little shaky", B { width: 0.014, hardness: 0.6, opacity: 0.85, size: 0.5, alpha: 0.7, streamline: 0.15, smooth: 0.1, jitter: 0.12, ..pen }),
		("draw_marker", "Marker", "Broad and see-through", B { width: 0.09, opacity: 0.6, cap: "square", ..pen }),
		("draw_airbrush", "Airbrush", "Soft spray", B { width: 0.25, hardness: 0.0, opacity: 0.5, alpha: 1.0, ..pen }),
		("draw_calligraphy", "Calligraphy", "Flat nib held at an angle", B { width: 0.06, nib: 0.2, ..pen }),
		("draw_vector", "Vector Pen", "Fitted Bezier curves with few points", B { streamline: 0.5, smooth: 0.5, curve: true, ..pen }),
	];
	list.into_iter()
		.map(|(id, label, desc, b)| {
			let p = |n: &str, v: f64, d: &str| PropDef::new(n, v).desc(d);
			Def::new(id, label, "drawing").desc(desc).props([
				p("width", b.width, "Line width").unit("length").min(0.0),
				p("hardness", b.hardness, "1 = sharp edge, 0 = airbrush").range(0.0, 1.0),
				p("opacity", b.opacity, "Strength of the colour").range(0.0, 1.0),
				p("pressure_width", b.size, "How much the pressure changes the width").range(0.0, 1.0),
				p("pressure_opacity", b.alpha, "How much the pressure changes the opacity").range(0.0, 1.0),
				p("pressure_curve", 1.0, "Below 1 a light hand is enough, above 1 it takes force").range(0.1, 10.0),
				p("streamline", b.streamline, "Stabiliser: the line trails the pen and loses its tremor").range(0.0, 1.0),
				p("smooth", b.smooth, "Smoothing of the finished line").range(0.0, 1.0),
				p("taper_start", b.taper, "Length over which the line gets thick").unit("length").min(0.0),
				p("taper_end", b.taper, "Length over which it gets thin again").unit("length").min(0.0),
				p("jitter", b.jitter, "Unsteady width").range(0.0, 1.0),
				p("nib", b.nib, "Thickness of a flat nib as a share of its width, 1 = round").range(0.0, 1.0),
				p("nib_angle", 40f64.to_radians(), "Direction of a flat nib").unit("angle"),
				PropDef::new("curve", b.curve).desc("Turn the line into Bezier curves"),
				p("tolerance", if b.curve { 0.25 } else { 0.05 }, "How far points may be left out or curves stray, in line widths").min(0.0),
				PropDef::choice("cap", match b.cap {
					"round" => &["round", "butt", "square"],
					_ => &["square", "round", "butt"],
				}),
			])
		})
		.collect()
}
pub fn definition(id: &str) -> Option<Def> {
	let id = if id.starts_with("draw_") { id.to_string() } else { format!("draw_{id}") };
	definitions().into_iter().find(|d| d.id == id)
}

/// A line that follows the pen as if pulled on a string: every point moves part of the way to the next. The end still
/// reaches the pen.
pub fn streamline(p: &mut [Vec3], k: f32) {
	let n = p.len();
	if n < 3 || k <= 0.0 {
		return;
	}
	let keep = k.clamp(0.0, 1.0) * 0.95;
	let raw = p.to_vec();
	for i in 1..n {
		p[i] = p[i - 1].lerp(raw[i], 1.0 - keep);
	}
	// what is missing at the end is spread over the last part, or the line would jump
	let gap = raw[n - 1] - p[n - 1];
	let reach = ((3.0 / (1.0 - keep)) as usize).clamp(1, n - 1);
	for i in 0..reach {
		let t = 1.0 - i as f32 / reach as f32;
		p[n - 1 - i] += gap * t * t * (3.0 - 2.0 * t);
	}
}

/// Make a stroke of raw pen points. Pressure may be empty.
pub fn stroke(d: &Def, given: &PropMap, points: &[Vec3], pressure: &[f32], closed: bool) -> Stroke {
	let f = |n: &str| {
		let v = d.get(given, n).f32();
		if v.is_finite() { v } else { 0.0 }
	};
	let width = f("width").max(0.0);
	let mut pts: Vec<Vec3> = points.to_vec();
	streamline(&mut pts, f("streamline"));
	let n = pts.len();
	let mut path = Path::new(pts, closed);
	let (kw, ka, curve) = (f("pressure_width"), f("pressure_opacity"), f("pressure_curve").max(0.01));
	for (i, k) in path.knots.iter_mut().enumerate() {
		let p = pressure.get(i).copied().filter(|p| p.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0).powf(curve);
		k.w = 1.0 + (p - 1.0) * kw;
		k.a = 1.0 + (p - 1.0) * ka;
	}
	let smooth = f("smooth").clamp(0.0, 1.0);
	if smooth > 0.0 && n > 2 {
		path.smooth(1.0, (smooth * 20.0).round() as usize, true, true, true);
	}
	let (jitter, nib) = (f("jitter"), f("nib").clamp(0.0, 1.0));
	let (ta, tb) = (f("taper_start").max(0.0), f("taper_end").max(0.0));
	if jitter > 0.0 || nib < 1.0 || ((ta > 0.0 || tb > 0.0) && !closed) {
		let len = path.length();
		let dir = Vec2::from_angle(f("nib_angle"));
		// short strokes keep the shape of their taper
		let k = if ta + tb > len { len / (ta + tb) } else { 1.0 };
		let (ta, tb) = (ta * k, tb * k);
		let old = path.points();
		let mut at = 0.0;
		for i in 0..n {
			if i > 0 {
				at += old[i].distance(old[i - 1]);
			}
			let w = &mut path.knots[i].w;
			if jitter > 0.0 {
				*w *= 1.0 + geo::noise(at / (width * 3.0).max(1e-6), 17) * jitter;
			}
			if nib < 1.0 {
				let t = (old[(i + 1).min(n - 1)] - old[i.saturating_sub(1)]).truncate().normalize_or_zero();
				let c = t.perp_dot(dir);
				*w *= (c * c + nib * nib * (1.0 - c * c)).sqrt();
			}
			if !closed {
				if ta > 0.0 && at < ta {
					*w *= (1.0 - (1.0 - at / ta).powi(2)).max(0.0).sqrt();
				}
				if tb > 0.0 && len - at < tb {
					*w *= (1.0 - (1.0 - (len - at) / tb).powi(2)).max(0.0).sqrt();
				}
			}
		}
	}
	let tol = f("tolerance").max(0.0) * width.max(1e-6);
	if d.get(given, "curve").as_bool().unwrap_or(false) && n > 2 {
		path = geo::fit_path(&path, tol.max(1e-6), 1.0);
	} else if tol > 0.0 && n > 2 {
		path = crate::modify::ops::thin(&path, tol, width);
	}
	let mut s = Stroke { width, hardness: f("hardness"), alpha: f("opacity"), cyclic: closed, cap: CapStyle::from_name(d.get(given, "cap").as_str().unwrap_or("round")).unwrap_or_default(), ..Default::default() };
	geo::set_paths(&mut s, &[path]);
	s.cyclic = closed;
	s
}

#[cfg(test)]
mod tests {
	use super::*;
	fn wave(n: usize, shake: f32) -> Vec<Vec3> {
		(0..n).map(|i| Vec3::new(i as f32 * 0.02, (i as f32 * 0.05).sin() + geo::noise(i as f32 * 0.9, 3) * shake, 0.0)).collect()
	}
	#[test]
	fn stabiliser_takes_the_tremor_and_reaches_the_end() {
		let raw = wave(200, 0.02);
		let mut p = raw.clone();
		streamline(&mut p, 0.8);
		assert!(p[199].distance(raw[199]) < 1e-5 && p[0] == raw[0]);
		let rough = |p: &[Vec3]| p.windows(3).map(|w| (w[0] + w[2] - w[1] * 2.0).length()).sum::<f32>();
		assert!(rough(&p) < rough(&raw) * 0.2, "{} {}", rough(&p), rough(&raw));
	}
	#[test]
	fn brushes_make_strokes() {
		let raw = wave(200, 0.0);
		let press: Vec<f32> = (0..200).map(|i| i as f32 / 199.0).collect();
		for d in definitions() {
			let s = stroke(&d, &PropMap::new(), &raw, &press, false);
			assert!(s.points.len() > 2 && s.points.len() < 200, "{}: {}", d.id, s.points.len());
			assert!(s.points.iter().all(|p| p.is_finite()) && s.pressure.iter().all(|p| p.is_finite() && *p >= 0.0));
			assert!(s.points[s.points.len() - 1].distance(raw[199]) < 1e-4, "{}", d.id);
		}
		let s = stroke(&definition("vector").unwrap(), &PropMap::new(), &raw, &[], false);
		assert!(s.points.len() < 16 && !s.handles.is_empty() && s.pressure.is_empty(), "{}", s.points.len());
		// one point is a dot
		assert_eq!(stroke(&definition("ink").unwrap(), &PropMap::new(), &[Vec3::ZERO], &[], false).points.len(), 1);
	}
}
