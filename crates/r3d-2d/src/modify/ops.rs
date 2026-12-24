//! What the modifiers do.
// one signature for all of them, also for those that only change what is there
#![allow(clippy::ptr_arg)]
use super::*;
use crate::boolean::{self, Op};
use crate::raster::ink::{from_oklab, to_oklab};
use crate::rig;
use crate::tween::curve;
use r3d_core::glam::{Quat, Vec3Swizzles, Vec4Swizzles};
use r3d_core::{FillRule, JoinStyle, Lattice};
use std::f32::consts::TAU;

/// Different for every piece and every use.
fn mix_seed(seed: u32, i: u32) -> u32 {
	seed.wrapping_mul(0x9e37_79b1) ^ i.wrapping_mul(0x85eb_ca77)
}
fn random3(i: u32, seed: u32) -> Vec3 {
	Vec3::new(geo::rand(i, seed), geo::rand(i, seed ^ 0x51), geo::rand(i, seed ^ 0xa7)) * 2.0 - 1.0
}
fn about(p: Vec3, m: Mat4) -> Mat4 {
	Mat4::from_translation(p) * m * Mat4::from_translation(-p)
}
fn turn_scale(angle: f32, scale: Vec2) -> Mat4 {
	Mat4::from_scale_rotation_translation(scale.extend(1.0), Quat::from_rotation_z(angle), Vec3::ZERO)
}
fn mid(b: (Vec3, Vec3)) -> Vec3 {
	(b.0 + b.1) * 0.5
}

pub fn noise(a: &Args, v: &mut Vec<Piece>) {
	let (amount, thick, strength, size, phase, seed) = (a.f("amount"), a.f("thickness"), a.f("strength"), a.f("size").max(1e-6), a.f("phase"), a.seed());
	let step = a.i("step");
	let epoch = if step > 0 { (a.c.time / step as f64).floor() as i64 as u32 } else { 0 };
	each(a, v, |p, i| {
		p.settle();
		let w = a.weights(&p.s);
		let key = mix_seed(seed ^ epoch.wrapping_mul(0x27d4_eb2f), i as u32 + 1);
		let mut l = geo::paths(&p.s);
		let mut j = 0;
		for q in &mut l {
			// handles would hide the wobble of long curves
			if q.curved() {
				*q = dense(&q.flat(size * 0.02), size * 0.5);
			} else if w.is_none() && q.knots.len() < 64 {
				*q = dense(q, size * 0.5);
			}
			let mut d = phase;
			let total = q.length().max(1e-9);
			let n = q.knots.len();
			let mut last = q.knots.first().map_or(Vec3::ZERO, |k| k.p);
			for k in 0..n {
				let kn = &mut q.knots[k];
				d += kn.p.distance(last) / size;
				last = kn.p;
				let f = w.as_ref().and_then(|w| w.get(j)).copied().unwrap_or(1.0);
				j += 1;
				// the end of a loop meets its start
				let near = if q.closed { ((total / size + phase - d) / 1.5).clamp(0.0, 1.0) } else { 1.0 };
				let r = |seed: u32| geo::noise3(d, seed) * near + geo::noise3(d - total / size, seed) * (1.0 - near);
				let s = r(key);
				kn.shift(Vec3::new(s.x, s.y, 0.0) * amount * f);
				if thick > 0.0 || strength > 0.0 {
					let t = r(key ^ 0x77);
					kn.w *= (1.0 + t.x * thick * f).max(0.0);
					kn.a = (kn.a * (1.0 + (t.y - 1.0) * 0.5 * strength * f)).clamp(0.0, 1.0);
				}
			}
		}
		let closed = p.s.cyclic;
		geo::set_paths(&mut p.s, &l);
		p.s.cyclic = closed;
	});
}
pub fn smooth(a: &Args, v: &mut Vec<Piece>) {
	let (f, n) = (a.f("factor"), a.i("repeat").clamp(0, 1000) as usize);
	let (pos, wid, alp) = (a.b("position"), a.b("thickness"), a.b("strength"));
	each(a, v, |p, _| {
		let w = a.weights(&p.s);
		paths(p, |l| {
			let old = w.is_some().then(|| l.clone());
			for q in l.iter_mut() {
				q.smooth(f, n, pos, wid, alp);
			}
			if let (Some(old), Some(w)) = (old, w) {
				for ((k, o), w) in l.iter_mut().flat_map(|l| &mut l.knots).zip(old.iter().flat_map(|l| &l.knots)).zip(w) {
					let mut m = o.mix(k, w);
					(m.l, m.r) = (o.l.lerp(k.l, w), o.r.lerp(k.r, w));
					*k = m;
				}
			}
		});
	});
}
pub fn thin(q: &Path, tol: f32, width: f32) -> Path {
	let q = if q.curved() { q.flat(tol * 0.5) } else { q.clone() };
	if q.knots.len() < 3 {
		return q;
	}
	let mut pts: Vec<Vec3> = q.points();
	let mut w: Vec<f32> = q.knots.iter().map(|k| k.w * width * 0.5).collect();
	if q.closed {
		// the seam is a point like any other: start at the one farthest from the middle
		pts.push(pts[0]);
		w.push(w[0]);
	}
	let n = q.knots.len();
	let keep = geo::simplify(&pts, &w, tol);
	let knots: Vec<Knot> = keep.into_iter().filter(|i| *i < n).map(|i| q.knots[i].clone()).collect();
	Path { knots, closed: q.closed }
}
pub fn simplify(a: &Args, v: &mut Vec<Piece>) {
	let (mode, d, steps) = (a.s("mode"), a.f("distance").max(1e-6), a.i("steps").clamp(0, 16));
	each(a, v, |p, _| {
		let width = if p.s.stroke { p.s.width } else { 0.0 };
		paths(p, |l| {
			for q in l.iter_mut() {
				*q = match mode.as_str() {
					"sample" => q.flat(d * 0.05).resample(d),
					"fit" => geo::fit_path(q, d, 0.9),
					"merge" => {
						let n = q.knots.len();
						let mut k: Vec<Knot> = Vec::with_capacity(n);
						for (i, x) in q.knots.iter().enumerate() {
							if k.last().is_none_or(|l| l.p.distance(x.p) > d) {
								k.push(x.clone());
							} else if i + 1 == n && !q.closed && k.len() > 1 {
								*k.last_mut().unwrap() = x.clone();
							}
						}
						Path { knots: k, closed: q.closed }
					}
					"fixed" => {
						let mut q = q.clone();
						for _ in 0..steps {
							let n = q.knots.len();
							if n < 4 {
								break;
							}
							let mut i = 0;
							q.knots.retain(|_| {
								i += 1;
								i % 2 == 1 || (i == n && !q.closed)
							});
						}
						q
					}
					_ => thin(q, d, width),
				};
			}
		});
	});
}
pub fn subdivide_path(q: &mut Path, levels: usize, round: bool) {
	for _ in 0..levels {
		let n = q.knots.len();
		if !(2..=500_000).contains(&n) {
			return;
		}
		if q.curved() {
			for i in (0..q.segs()).rev() {
				q.insert(i, 0.5);
			}
			continue;
		}
		let mut out = Vec::with_capacity(n * 2);
		for i in 0..q.segs() {
			let (x, y) = q.seg(i);
			out.push(x.clone());
			out.push(x.mix(y, 0.5));
		}
		if !q.closed {
			out.push(q.knots[n - 1].clone());
		}
		if round {
			// cubic B-spline: old points a quarter towards the middles beside them
			let m = out.len();
			for i in (0..m).step_by(2) {
				if q.closed || (i > 0 && i + 1 < m) {
					let mids = (out[(i + m - 1) % m].p + out[(i + 1) % m].p) * 0.5;
					let d = (mids - out[i].p) * 0.5;
					out[i].shift(d);
				}
			}
		}
		q.knots = out;
	}
}
pub fn subdivide(a: &Args, v: &mut Vec<Piece>) {
	let (n, round) = (a.i("levels").clamp(0, 6) as usize, a.b("smooth"));
	each(a, v, |p, _| paths(p, |l| l.iter_mut().for_each(|q| subdivide_path(q, n, round))));
}
pub fn thickness(a: &Args, v: &mut Vec<Piece>) {
	let (f, add, uniform, t0, t1) = (a.f("factor"), a.f("add"), a.b("uniform"), a.f("taper_start"), a.f("taper_end"));
	each(a, v, |p, _| {
		let w = a.weights(&p.s);
		if uniform {
			p.s.pressure = Default::default();
		}
		if w.is_none() && t0 <= 0.0 && t1 <= 0.0 {
			p.s.width = (p.s.width * f + add / geo::plane_scale(&p.m).max(1e-9)).max(0.0);
			return;
		}
		p.settle();
		let mut l = geo::paths(&p.s);
		let base = p.s.width.max(1e-9);
		let mut j = 0;
		for q in &mut l {
			if t0 > 0.0 || t1 > 0.0 {
				let len = q.flat(boolean::extent(&p.s) * 1e-3).length();
				// a taper needs points to show
				if q.knots.len() < 24 && w.is_none() {
					*q = dense(&q.flat(len.max(1e-6) * 1e-3), len.max(1e-6) / 32.0);
				}
			}
			let total = q.length().max(1e-9);
			let mut d = 0.0;
			let mut last = q.knots.first().map_or(Vec3::ZERO, |k| k.p);
			for k in &mut q.knots {
				d += k.p.distance(last);
				last = k.p;
				let u = d / total;
				let g = w.as_ref().and_then(|w| w.get(j)).copied().unwrap_or(1.0);
				j += 1;
				let taper = |u: f32, t: f32| if t > 0.0 { (u / t).clamp(0.0, 1.0).sqrt() } else { 1.0 };
				let want = (k.w * f + add / base) * taper(u, t0) * taper(1.0 - u, t1);
				k.w = (k.w + (want - k.w) * g).max(0.0);
			}
		}
		let closed = p.s.cyclic;
		geo::set_paths(&mut p.s, &l);
		p.s.cyclic = closed;
	});
}
fn targets(a: &Args) -> (bool, bool) {
	let t = a.s("target");
	(t != "fill", t != "stroke")
}
pub fn opacity(a: &Args, v: &mut Vec<Piece>) {
	let (f, h, (line, fill)) = (a.f("factor").max(0.0), a.f("hardness"), targets(a));
	each(a, v, |p, _| {
		p.s.hardness *= h;
		if let Some(w) = a.weights(&p.s) {
			let o: Vec<f32> = (0..w.len()).map(|i| (p.s.opacity.get(i).copied().unwrap_or(1.0) * (1.0 + (f - 1.0) * w[i])).clamp(0.0, 1.0)).collect();
			p.s.opacity = o.into();
			return;
		}
		if line && fill {
			p.s.alpha = (p.s.alpha * f).min(1.0);
		} else if line {
			p.s.stroke_color.w = (p.s.stroke_color.w * f).min(1.0);
			p.s.stroke_paint.stops.iter_mut().for_each(|x| x.color.w = (x.color.w * f).min(1.0));
		} else {
			fade_fill(&mut p.s, f);
		}
	});
}
pub fn tint(a: &Args, v: &mut Vec<Piece>) {
	let (c, f, keep, (line, fill)) = (a.color("color"), a.f("factor"), a.b("keep_light"), targets(a));
	let goal = to_oklab(c.xyz());
	let to = |k: Vec4, f: f32| {
		let want = if keep { from_oklab(goal.yz().extend(0.0).zxy() + Vec3::X * to_oklab(k.xyz()).x) } else { c.xyz() };
		k.xyz().lerp(want.max(Vec3::ZERO), f).extend(k.w)
	};
	each(a, v, |p, _| {
		if let Some(w) = a.weights(&p.s).filter(|_| line) {
			let base = p.s.stroke_color;
			let has = !p.s.colors.is_empty();
			// colours of points are laid over that of the stroke by their alpha
			p.s.colors = w.iter().enumerate().map(|(i, w)| if has { to(p.s.colors[i], f * w) } else { to(base, f * w) }).collect();
			if fill {
				recolor(&mut p.s, false, true, |k| to(k, f));
			}
			return;
		}
		recolor(&mut p.s, line, fill, |k| to(k, f));
	});
}
pub fn color(a: &Args, v: &mut Vec<Piece>) {
	let (h, s, l, (line, fill)) = (a.f("hue"), a.f("saturation"), a.f("value"), targets(a));
	let f = |c: Vec4| {
		let k = to_oklab(c.xyz());
		let ab = k.yz().rotate(Vec2::from_angle(h)) * s;
		(from_oklab(Vec3::new(k.x, ab.x, ab.y)).max(Vec3::ZERO) * l).extend(c.w)
	};
	each(a, v, |p, _| recolor(&mut p.s, line, fill, f));
}
pub fn offset(a: &Args, v: &mut Vec<Piece>) {
	let (loc, rot, scale, center, step) = (a.v3("location"), a.f("rotation"), a.v2("scale"), a.s("pivot") == "center", a.v3("step"));
	let (rl, rr, rs, seed) = (a.v3("random_location"), a.f("random_rotation"), a.f("random_scale"), a.seed());
	each(a, v, |p, i| {
		let r = mix_seed(seed, i as u32);
		let turn = rot + (geo::rand(1, r) * 2.0 - 1.0) * rr;
		let size = scale * (1.0 + (geo::rand(2, r) * 2.0 - 1.0) * rs).max(0.0);
		let shift = loc + step * i as f32 + random3(3, r) * rl;
		let about_ = if center { piece_box(p).map_or(Vec3::ZERO, mid) } else { Vec3::ZERO };
		let m = Mat4::from_translation(shift) * about(about_, turn_scale(turn, size));
		if a.s("group").is_empty() { p.m = m * p.m } else { warp(a, p, 0.0, |q| m.transform_point3(q)) }
	});
}
/// Split off what the filters let through.
fn split(a: &Args, v: &mut Vec<Piece>) -> (Vec<Piece>, Vec<Piece>) {
	std::mem::take(v).into_iter().partition(|p| a.wants(p))
}
pub fn repeat(a: &Args, v: &mut Vec<Piece>) {
	let (mine, rest) = split(a, v);
	v.extend(rest);
	let mode = a.s("mode");
	let count = a.i("count").clamp(0, 10_000) as usize;
	let rows = if mode == "grid" { a.i("count_y").clamp(1, 1000) as usize } else { 1 };
	let total = (count * rows).min(200_000 / mine.len().max(1) + 1);
	let (off, rot, scale, pivot) = (a.v3("offset"), a.f("rotation"), a.v2("scale"), a.v3("pivot"));
	let (radius, arc, turn, shift) = (a.f("radius"), a.f("arc"), a.b("turn"), a.f("shift"));
	let (o0, o1, tone, tint) = (a.f("start_opacity"), a.f("end_opacity"), a.color("end_color"), a.f("color_factor"));
	let (rl, rr, rs, seed) = (a.v3("random_location"), a.f("random_rotation"), a.f("random_scale"), a.seed());
	let mut sets: Vec<Vec<Piece>> = Vec::with_capacity(total);
	for i in 0..total {
		let k = i as f32 + shift;
		let grow = Vec2::new(scale.x.max(0.0).powf(k), scale.y.max(0.0).powf(k));
		let mut m = match mode.as_str() {
			"circle" => {
				// a full circle has no copy on top of the first
				let n = if (arc.abs() - TAU).abs() < 1e-3 { count } else { count.saturating_sub(1) }.max(1) as f32;
				let t = arc * k / n;
				let at = Vec2::from_angle(t) * radius;
				Mat4::from_translation(pivot + at.extend(0.0)) * turn_scale(if turn { t } else { 0.0 } + rot * k, grow)
			}
			"grid" => {
				let (x, y) = ((i % count) as f32 + shift, (i / count) as f32);
				Mat4::from_translation(Vec3::new(off.x * x, off.y * y, off.z * i as f32)) * about(pivot, turn_scale(rot * k, grow))
			}
			_ => Mat4::from_translation(off * k) * about(pivot, turn_scale(rot * k, grow)),
		};
		if rl != Vec3::ZERO || rr != 0.0 || rs != 0.0 {
			let r = mix_seed(seed, i as u32 + 1);
			m = Mat4::from_translation(random3(1, r) * rl) * m * about(pivot, turn_scale((geo::rand(2, r) * 2.0 - 1.0) * rr, Vec2::splat((1.0 + (geo::rand(3, r) * 2.0 - 1.0) * rs).max(0.0))));
		}
		let u = if total > 1 { i as f32 / (total - 1) as f32 } else { 0.0 };
		let alpha = o0 + (o1 - o0) * u;
		sets.push(
			mine.iter()
				.map(|p| {
					let mut p = p.clone();
					p.m = m * p.m;
					p.s.alpha *= alpha;
					if tint > 0.0 {
						recolor(&mut p.s, true, true, |c| c.xyz().lerp(tone.xyz(), tint * u).extend(c.w));
					}
					p
				})
				.collect(),
		);
	}
	if a.b("below") {
		sets.reverse();
	}
	v.extend(sets.into_iter().flatten());
}
pub fn mirror(a: &Args, v: &mut Vec<Piece>) {
	let c = a.object("object").map_or(a.v3("center"), |o| a.from_object(o).w_axis.truncate());
	for (on, s) in [(a.b("x"), Vec3::new(-1.0, 1.0, 1.0)), (a.b("y"), Vec3::new(1.0, -1.0, 1.0))] {
		if on {
			let m = about(c, Mat4::from_scale(s));
			let copies: Vec<Piece> = v.iter().filter(|p| a.wants(p)).map(|p| Piece { m: m * p.m, ..p.clone() }).collect();
			v.extend(copies);
		}
	}
}
pub fn build(a: &Args, v: &mut Vec<Piece>) {
	let mut t = a.f("progress");
	if a.b("use_time") {
		t = ((a.c.time as f32 - a.f("start")) / a.f("length").max(1e-3)).clamp(0.0, 1.0);
	}
	let (mode, how, fill, ease, overlap) = (a.s("mode"), a.s("transition"), a.s("fill"), a.s("ease"), a.f("overlap").clamp(0.0, 0.99));
	if how == "shrink" {
		t = 1.0 - t;
	}
	let mine: Vec<usize> = (0..v.len()).filter(|i| a.wants(&v[*i])).collect();
	let mut len: Vec<f32> = mine.iter().map(|i| if v[*i].s.stroke { length(&v[*i]) } else { 0.0 }).collect();
	let mean = len.iter().sum::<f32>() / len.iter().filter(|l| **l > 0.0).count().max(1) as f32;
	// fills without a line take their turn too
	len.iter_mut().filter(|l| **l <= 0.0).for_each(|l| *l = if mean > 0.0 { mean } else { 1.0 });
	let longest = len.iter().copied().fold(1e-9, f32::max);
	let mut at = 0.0;
	let begins: Vec<f32> = len
		.iter()
		.map(|l| {
			let b = at;
			at += l * (1.0 - overlap);
			b
		})
		.collect();
	let all = begins.iter().zip(&len).map(|(b, l)| b + l).fold(1e-9, f32::max);
	let mut gone = vec![false; v.len()];
	for (n, &i) in mine.iter().enumerate() {
		let u = match mode.as_str() {
			"concurrent" => t * longest / len[n],
			"together" => t,
			_ => (t * all - begins[n]) / len[n],
		};
		let u = curve(&ease, u.clamp(0.0, 1.0));
		let s = &mut v[i].s;
		let f = match fill.as_str() {
			"with" => u,
			"at_once" => (u > 0.0) as u8 as f32,
			_ => ((u - 0.7) / 0.3).clamp(0.0, 1.0),
		};
		let (a0, a1) = (s.trim_start, s.trim_end);
		if how == "vanish" {
			s.trim_start = a0 + (a1 - a0) * u.clamp(0.0, 1.0);
			fade_fill(s, 1.0 - u.clamp(0.0, 1.0));
			gone[i] = u >= 1.0;
		} else {
			s.trim_end = a0 + (a1 - a0) * u.clamp(0.0, 1.0);
			if s.fill {
				fade_fill(s, f.clamp(0.0, 1.0));
			}
			gone[i] = u <= 0.0;
		}
	}
	let mut i = 0;
	v.retain(|_| {
		i += 1;
		!gone[i - 1]
	});
}
pub fn lattice(a: &Args, v: &mut Vec<Piece>) {
	let Some(o) = a.object("object") else { return };
	let Some(l) = a.c.doc.objects.get(o).and_then(|x| x.data_id::<Lattice>()).and_then(|l| a.c.doc.lattices.get(l)) else { return };
	let (m, k, step) = (a.from_object(o), a.f("strength"), step_of(a, v));
	let inv = m.inverse();
	if !inv.is_finite() {
		return;
	}
	each(a, v, |p, _| warp(a, p, step, |q| q + m.transform_vector3(rig::lattice(l, inv.transform_point3(q))) * k));
}
pub fn armature(a: &Args, v: &mut Vec<Piece>) {
	let Some(o) = a.object("object") else { return };
	let limbs = rig::limbs(a.c, o, a.from_object(o));
	if limbs.is_empty() {
		return;
	}
	let (bone, auto, falloff, keep, k) = (a.s("bone"), a.b("automatic"), a.f("falloff"), a.b("keep_volume"), a.f("strength"));
	if !bone.is_empty() {
		if let Some(l) = limbs.iter().find(|l| l.name == bone) {
			each(a, v, |p, _| if k >= 1.0 && a.s("group").is_empty() { p.m = l.m * p.m } else { warp(a, p, 0.0, |q| q.lerp(l.m.transform_point3(q), k)) });
		}
		return;
	}
	let step = step_of(a, v);
	each(a, v, |p, _| {
		p.settle();
		if step > 0.0 {
			refine(&mut p.s, step);
		}
		let n = p.s.points.len();
		let stored: Vec<Option<&r3d_core::Buf<f32>>> = limbs.iter().map(|l| p.s.groups.get(&l.name).filter(|w| w.len() == n && !auto)).collect();
		let use_stored = stored.iter().any(|w| w.is_some());
		let limit = a.weights(&p.s);
		let mut knots: Vec<Path> = geo::paths(&p.s);
		for (i, x) in knots.iter_mut().flat_map(|l| &mut l.knots).enumerate() {
			let w: Vec<f32> = if use_stored { stored.iter().map(|w| w.map_or(0.0, |w| w[i])).collect() } else { rig::auto_weights(x.p.xy(), &limbs, falloff) };
			let f = k * limit.as_ref().map_or(1.0, |l| l[i]);
			// handles move with the weights of their point
			x.map(|q| q.lerp(rig::skin(q, &limbs, &|j| w[j], keep), f));
		}
		geo::set_paths(&mut p.s, &knots);
	});
}
pub fn hook(a: &Args, v: &mut Vec<Piece>) {
	let Some(o) = a.object("object") else { return };
	let now = a.from_object(o);
	let c = a.v3("center");
	let m = match a.value("rest") {
		Value::List(l) if l.len() == 16 => {
			let mut x = [0f32; 16];
			l.iter().zip(&mut x).for_each(|(v, x)| *x = v.f32());
			now * Mat4::from_cols_array(&x).inverse()
		}
		_ => Mat4::from_translation(now.w_axis.truncate() - c),
	};
	if !m.is_finite() {
		return;
	}
	let (r, k, step) = (a.f("radius"), a.f("strength"), step_of(a, v));
	each(a, v, |p, _| {
		warp(a, p, step, |q| {
			let f = if r > 0.0 { let u = (1.0 - q.distance(c) / r).clamp(0.0, 1.0); u * u * (3.0 - 2.0 * u) } else { 1.0 };
			q.lerp(m.transform_point3(q), f * k)
		})
	});
}
/// The line moved sideways, corners kept in proportion.
pub fn parallel(q: &Path, d: f32, tol: f32) -> Path {
	let q = q.flat(tol);
	let n = q.knots.len();
	if n < 2 {
		return q;
	}
	let p: Vec<Vec2> = q.knots.iter().map(|k| k.p.truncate()).collect();
	let dir = |i: usize, j: usize| (p[j] - p[i]).normalize_or_zero();
	let knots = (0..n)
		.map(|i| {
			let a = if i > 0 || q.closed { dir((i + n - 1) % n, i) } else { Vec2::ZERO };
			let b = if i + 1 < n || q.closed { dir(i, (i + 1) % n) } else { Vec2::ZERO };
			let t = (a + b).normalize_or(a);
			let c = t.dot(if a == Vec2::ZERO { b } else { a }).abs().max(0.35);
			let mut k = q.knots[i].clone();
			k.shift((t.perp() * d / c).extend(0.0));
			k
		})
		.collect();
	Path { knots, closed: q.closed }
}
pub fn multiple(a: &Args, v: &mut Vec<Piece>) {
	let n = a.i("count").clamp(1, 100) as usize;
	let (d, side, ft, fo, jitter, seed) = (a.f("distance"), a.f("offset"), a.f("fade_thickness"), a.f("fade_opacity"), a.f("jitter"), a.seed());
	let mut out = Vec::with_capacity(v.len() * n);
	for (i, p) in std::mem::take(v).into_iter().enumerate() {
		if !a.wants(&p) || !p.s.stroke {
			out.push(p);
			continue;
		}
		let half = (n as f32 - 1.0) * 0.5;
		for k in 0..n {
			let mut c = p.clone();
			let x = k as f32 - half;
			let r = 1.0 + (geo::rand(k as u32, mix_seed(seed, i as u32)) * 2.0 - 1.0) * jitter;
			let shift = (x + side * half) * d * r;
			let far = if half > 0.0 { x.abs() / half } else { 0.0 };
			c.s.fill &= k == 0;
			let tol = boolean::extent(&c.s) * 2e-4;
			paths(&mut c, |l| l.iter_mut().for_each(|q| *q = parallel(q, shift, tol)));
			c.s.width *= 1.0 - far * ft;
			c.s.alpha *= 1.0 - far * fo;
			out.push(c);
		}
	}
	*v = out;
}
pub fn dash(a: &Args, v: &mut Vec<Piece>) {
	let (d, g) = (a.f("dash").max(0.0), a.f("gap").max(0.0));
	let or = |x: f32, y: f32| if x > 0.0 { x } else { y };
	let list = [d, g, or(a.f("dash_2"), d), or(a.f("gap_2"), g)];
	let off = a.f("offset") - a.f("speed") * (a.c.time / a.c.fps()) as f32;
	each(a, v, |p, _| {
		let k = geo::plane_scale(&p.m).max(1e-9);
		p.s.dash = if list.iter().sum::<f32>() > 1e-6 { list.iter().map(|x| x / k).collect() } else { Vec::new() };
		p.s.dash_offset = off / k;
	});
}
pub fn outline(a: &Args, v: &mut Vec<Piece>) {
	let (w, c, only, each_, exact) = (a.f("width").max(0.0), a.color("color"), a.b("only"), a.b("separate"), a.b("exact"));
	let border = |p: &Piece| {
		let mut o = p.clone();
		let k = geo::plane_scale(&p.m).max(1e-9);
		let s = &mut o.s;
		if exact {
			o.settle();
			let s = &mut o.s;
			let tol = boolean::extent(s) * 2e-4;
			let all = boolean::covered(s, tol);
			let ring = boolean::combine(&boolean::offset(&all, w, JoinStyle::Round, 4.0, tol), &all, Op::Subtract);
			*s = boolean::shape(&ring, s, boolean::height(s), 0.0);
			(s.stroke, s.fill) = (false, true);
		} else {
			let old = if s.stroke { s.width } else { 0.0 };
			let new = old + 2.0 * w / k;
			if !s.pressure.is_empty() && new > 0.0 {
				s.pressure = s.pressure.iter().map(|p| (old * p + 2.0 * w / k) / new).collect();
			}
			(s.width, s.stroke, s.hardness) = (new, true, 1.0);
			s.join = if s.join == JoinStyle::Bevel { JoinStyle::Round } else { s.join };
		}
		let s = &mut o.s;
		(s.stroke_color, s.fill_color) = (c, c);
		(s.stroke_paint, s.fill_paint) = Default::default();
		s.colors = Default::default();
		o
	};
	if exact {
		// true rings have nothing inside: they may lie anywhere
		let rings: Vec<Piece> = v.par_iter().filter(|p| a.wants(p)).map(border).collect();
		if only {
			v.retain(|p| !a.wants(p));
		}
		v.splice(0..0, rings);
		return;
	}
	if each_ {
		*v = std::mem::take(v).into_iter().flat_map(|p| if !a.wants(&p) { vec![p] } else if only { vec![border(&p)] } else { vec![border(&p), p] }).collect();
		return;
	}
	let b: Vec<Piece> = v.iter().filter(|p| a.wants(p)).map(border).collect();
	if only {
		v.retain(|p| !a.wants(p));
	}
	v.splice(0..0, b);
}
/// Longer or shorter at both ends; `bend` goes on along the arc the ends describe.
pub fn extend(q: &Path, start: f32, end: f32, bend: bool, tol: f32) -> Path {
	let mut q = q.flat(tol);
	if q.closed || q.knots.len() < 2 {
		return q;
	}
	let len = q.length();
	for (d, back) in [(end, false), (start, true)] {
		if back {
			q.reverse();
		}
		if d > 0.0 {
			let n = q.knots.len();
			let last = q.knots[n - 1].clone();
			// direction and mean turn over the last tenth
			let (mut l, mut i) = (0.0, n - 1);
			let mut turn = 0.0;
			let dir = |i: usize| (q.knots[i].p - q.knots[i - 1].p).truncate().normalize_or_zero();
			while i > 1 && l < len * 0.1 {
				turn += dir(i - 1).angle_to(dir(i));
				l += q.knots[i].p.distance(q.knots[i - 1].p);
				i -= 1;
			}
			let mut t = dir(n - 1);
			let steps = if bend && turn.abs() > 1e-4 && l > 0.0 { 32 } else { 1 };
			let each = if steps > 1 { (turn / l * d / steps as f32).clamp(-0.5, 0.5) } else { 0.0 };
			let mut at = last.p;
			for _ in 0..steps {
				t = t.rotate(Vec2::from_angle(each));
				at += (t * d / steps as f32).extend(0.0);
				q.knots.push(Knot { p: at, l: at, r: at, ..last.clone() });
			}
		} else if d < 0.0 {
			let keep = q.length() + d;
			if keep <= 0.0 {
				q.knots.clear();
				return q;
			}
			let (mut l, mut i) = (0.0, 0);
			while i + 2 < q.knots.len() && l + q.knots[i].p.distance(q.knots[i + 1].p) < keep {
				l += q.knots[i].p.distance(q.knots[i + 1].p);
				i += 1;
			}
			let (a, b) = (&q.knots[i], &q.knots[i + 1]);
			let k = a.mix(b, ((keep - l) / a.p.distance(b.p).max(1e-12)).clamp(0.0, 1.0));
			q.knots.truncate(i + 1);
			q.knots.push(k);
		}
		if back {
			q.reverse();
		}
	}
	q
}
pub fn lengthen(a: &Args, v: &mut Vec<Piece>) {
	let (rel, s, e, bend) = (a.s("mode") != "absolute", a.f("start"), a.f("end"), a.b("curvature"));
	each(a, v, |p, _| {
		let tol = boolean::extent(&p.s) * geo::plane_scale(&p.m) * 2e-4;
		paths(p, |l| {
			for q in l.iter_mut() {
				let k = if rel { q.flat(tol).length() } else { 1.0 };
				*q = extend(q, s * k, e * k, bend, tol);
			}
			l.retain(|q| !q.knots.is_empty());
		})
	});
	v.retain(|p| !p.s.points.is_empty());
}
pub fn envelope(a: &Args, v: &mut Vec<Piece>) {
	let (fill, spread, skip, k) = (a.s("mode") == "fill", a.i("spread").max(1) as usize, a.i("skip").max(0) as usize + 1, a.f("thickness"));
	each(a, v, |p, _| {
		let tol = boolean::extent(&p.s) * geo::plane_scale(&p.m) * 2e-3;
		paths(p, |l| {
			let mut out = Vec::new();
			for q in l.iter() {
				let q = q.flat(tol);
				let n = q.knots.len();
				let end = if q.closed { n } else { n.saturating_sub(spread) };
				for i in (0..end).step_by(skip) {
					let (x, y) = (&q.knots[i], &q.knots[(i + spread) % n]);
					if fill {
						let (x1, y1) = (&q.knots[(i + skip).min(if q.closed { usize::MAX } else { n - 1 }) % n], &q.knots[if q.closed { (i + spread + skip) % n } else { (i + spread + skip).min(n - 1) }]);
						out.push(Path { knots: vec![x.clone(), y.clone(), y1.clone(), x1.clone()], closed: true });
					} else {
						out.push(Path { knots: vec![x.clone(), y.clone()], closed: false });
					}
				}
			}
			out.iter_mut().flat_map(|p| &mut p.knots).for_each(|k| (k.l, k.r) = (k.p, k.p));
			*l = out;
		});
		p.s.width *= k;
		if fill {
			if !p.s.fill {
				(p.s.fill_color, p.s.fill_paint) = (p.s.stroke_color, p.s.stroke_paint.clone());
			}
			(p.s.fill, p.s.stroke, p.s.fill_rule) = (true, false, FillRule::NonZero);
			// all threads wound the same way, or they would cancel out
			let mut l = geo::paths(&p.s);
			for q in &mut l {
				if geo::area(&q.points().iter().map(|p| p.truncate()).collect::<Vec<_>>()) < 0.0 {
					q.reverse();
				}
			}
			geo::set_paths(&mut p.s, &l);
		} else {
			p.s.fill = false;
		}
	});
}
pub fn retime(a: &Args, t: f64) -> f64 {
	let (s, e) = (a.f("start") as f64, a.f("end") as f64);
	let u = (t - s) * a.f("scale") as f64 + s - a.f("offset") as f64;
	let n = (e - s + 1.0).max(1.0);
	match a.s("mode").as_str() {
		"reverse" => e - (u - s),
		"loop" => s + (u - s).rem_euclid(n),
		"ping_pong" => {
			let k = (u - s).rem_euclid((2.0 * (n - 1.0)).max(1.0));
			s + if k > n - 1.0 { 2.0 * (n - 1.0) - k } else { k }
		}
		"fixed" => a.f("frame") as f64,
		_ => u,
	}
}
/// Limit a stroke to the part from `a` to `b` of what it shows now.
pub fn trim_to(s: &mut Stroke, a: f32, b: f32, off: f32) {
	let (t0, t1) = (s.trim_start, s.trim_end);
	(s.trim_start, s.trim_end) = (t0 + (t1 - t0) * a, t0 + (t1 - t0) * b);
	s.trim_offset += off;
}
pub fn trim(a: &Args, v: &mut Vec<Piece>) {
	let (s, e, o) = (a.f("start").clamp(0.0, 1.0), a.f("end").clamp(0.0, 1.0), a.f("offset"));
	let (s, e) = (s.min(e), s.max(e));
	if s <= 0.0 && e >= 1.0 {
		return;
	}
	if a.s("mode") != "together" {
		each(a, v, |p, _| trim_to(&mut p.s, s, e, o));
		return;
	}
	let len: Vec<f32> = v.iter().map(|p| if a.wants(p) { length(p) } else { 0.0 }).collect();
	let all: f32 = len.iter().sum::<f32>().max(1e-9);
	// the window may wrap round the end of the last line
	let (from, to) = ((s + o).rem_euclid(1.0) * all, (s + o).rem_euclid(1.0) * all + (e - s) * all);
	let mut at = 0.0;
	let mut out = Vec::with_capacity(v.len());
	for (p, l) in std::mem::take(v).into_iter().zip(len) {
		if l <= 0.0 {
			if !a.wants(&p) {
				out.push(p);
			}
			continue;
		}
		for shift in [0.0, all] {
			let (x, y) = (((from - shift - at) / l).max(0.0), ((to - shift - at) / l).min(1.0));
			if y > x {
				let mut q = p.clone();
				trim_to(&mut q.s, x, y, 0.0);
				out.push(q);
			}
		}
		at += l;
	}
	*v = out;
}
/// Corners replaced by arcs.
pub fn rounded(q: &Path, r: f32) -> Path {
	let n = q.knots.len();
	if n < 3 || r <= 0.0 {
		return q.clone();
	}
	let out_dir = |i: usize| {
		let (a, b) = q.seg(i);
		(a.r - a.p).normalize_or((b.l - a.p).normalize_or((b.p - a.p).normalize_or_zero()))
	};
	let in_dir = |i: usize| {
		let (a, b) = q.seg((i + n - 1) % n);
		(b.p - b.l).normalize_or((b.p - a.r).normalize_or((b.p - a.p).normalize_or_zero()))
	};
	let len = |i: usize| {
		let (a, b) = q.seg(i);
		let k = geo::cubic_steps(a.p, a.r, b.l, b.p, a.p.distance(b.p).max(1e-9) * 1e-2);
		(0..k).map(|j| geo::cubic(a.p, a.r, b.l, b.p, j as f32 / k as f32).distance(geo::cubic(a.p, a.r, b.l, b.p, (j + 1) as f32 / k as f32))).sum::<f32>()
	};
	let lens: Vec<f32> = (0..q.segs()).map(len).collect();
	// how far each corner is cut back
	let cut: Vec<f32> = (0..n)
		.map(|i| {
			if !q.closed && (i == 0 || i == n - 1) {
				return 0.0;
			}
			let phi = in_dir(i).dot(out_dir(i)).clamp(-1.0, 1.0).acos();
			if phi < 0.02 { 0.0 } else { (r * (phi * 0.5).tan()).min(lens[(i + n - 1) % n].min(lens[i % lens.len()]) * 0.5) }
		})
		.collect();
	let mut knots: Vec<Knot> = Vec::with_capacity(n * 2);
	for i in 0..q.segs() {
		let (a, b) = q.seg(i);
		let l = lens[i].max(1e-12);
		let (t0, t1) = (cut[i] / l, 1.0 - cut[(i + 1) % n] / l);
		let mut s = Path { knots: vec![a.clone(), b.clone()], closed: false };
		(s.knots[0].l, s.knots[1].r) = (a.p, b.p);
		if t1 < 1.0 {
			let k = s.insert(0, t1.max(t0));
			s.knots.truncate(k + 1);
		}
		if t0 > 0.0 {
			s.insert(0, (t0 / t1.max(1e-6)).min(1.0));
			s.knots.remove(0);
		}
		knots.append(&mut s.knots);
	}
	// each corner now has two knots: the end of one piece and the start of the next
	let m = knots.len();
	let mut out: Vec<Knot> = Vec::with_capacity(m);
	for i in 0..n {
		if !q.closed && (i == 0 || i == n - 1) {
			out.push(if i == 0 { knots[0].clone() } else { knots[m - 1].clone() });
			continue;
		}
		let (mut a, mut b) = (knots[(2 * i + m - 1) % m].clone(), knots[2 * i % m].clone());
		if cut[i] <= 0.0 {
			a.r = b.r;
			out.push(a);
			continue;
		}
		let c = q.knots[i].p;
		let phi = in_dir(i).dot(out_dir(i)).clamp(-1.0, 1.0).acos();
		// handle length of a circular arc, as a share of the way to the corner
		let h = 4.0 / 3.0 * (phi * 0.25).tan() / (phi * 0.5).tan();
		a.r = a.p.lerp(c, h);
		b.l = b.p.lerp(c, h);
		out.push(a);
		out.push(b);
	}
	Path { knots: out, closed: q.closed }
}
pub fn round(a: &Args, v: &mut Vec<Piece>) {
	let r = a.f("radius");
	each(a, v, |p, _| paths(p, |l| l.iter_mut().for_each(|q| *q = rounded(q, r))));
}
pub fn zigzag(a: &Args, v: &mut Vec<Piece>) {
	let (h, d, smooth) = (a.f("amplitude"), a.f("length").max(1e-5), a.b("smooth"));
	each(a, v, |p, _| {
		paths(p, |l| {
			for q in l.iter_mut() {
				let f = q.flat(d * 0.02);
				let n = ((f.length() / d * 2.0).round() as usize).clamp(2, 200_000);
				let n = if q.closed { n + n % 2 } else { n };
				let mut s = f.spread(n);
				let pts = s.points();
				let m = pts.len();
				for (i, k) in s.knots.iter_mut().enumerate() {
					let (x, y) = if q.closed { (pts[(i + m - 1) % m], pts[(i + 1) % m]) } else { (pts[i.saturating_sub(1)], pts[(i + 1).min(m - 1)]) };
					let side = if !q.closed && (i == 0 || i == m - 1) { 0.0 } else if i % 2 == 0 { 1.0 } else { -1.0 };
					k.shift(((y - x).truncate().normalize_or_zero().perp() * h * side).extend(0.0));
				}
				if smooth {
					s.auto_handles();
				}
				*q = s;
			}
		})
	});
}
pub fn wiggle(a: &Args, v: &mut Vec<Piece>) {
	let (h, d, speed, smooth, seed) = (a.f("amount"), a.f("size").max(1e-5), a.f("speed"), a.b("smooth"), a.seed());
	let t = (a.c.time / a.c.fps()) as f32 * speed;
	each(a, v, |p, i| {
		paths(p, |l| {
			for (j, q) in l.iter_mut().enumerate() {
				let mut s = q.flat(d * 0.02).resample(d);
				let key = mix_seed(seed, (i * 131 + j) as u32);
				for (n, k) in s.knots.iter_mut().enumerate() {
					let r = geo::noise3(t + geo::rand(n as u32, key) * 7.0, mix_seed(key, n as u32));
					k.shift(Vec3::new(r.x, r.y, 0.0) * h);
				}
				if smooth {
					s.auto_handles();
				}
				*q = s;
			}
		})
	});
}
pub fn offset_path(a: &Args, v: &mut Vec<Piece>) {
	let d = a.f("amount");
	let join = match a.s("join").as_str() {
		"miter" => JoinStyle::Miter,
		"bevel" => JoinStyle::Bevel,
		_ => JoinStyle::Round,
	};
	let miter = a.f("miter_limit").max(1.0);
	each(a, v, |p, _| {
		p.settle();
		let tol = boolean::extent(&p.s) * 2e-4;
		if p.s.cyclic {
			let c = boolean::offset(&boolean::area_of(&p.s, tol), d, join, miter, tol);
			p.s = Stroke { stroke: p.s.stroke, ..boolean::shape(&c, &p.s, boolean::height(&p.s), 0.0) };
		} else {
			paths(p, |l| l.iter_mut().for_each(|q| *q = parallel(q, d, tol)));
		}
	});
	v.retain(|p| !p.s.points.is_empty());
}
pub fn twist(a: &Args, v: &mut Vec<Piece>) {
	let Some(b) = extent(a, v) else { return };
	let (angle, r, step) = (a.f("angle"), a.f("radius"), step_of(a, v));
	let c = mid(b) + a.v3("center");
	let r = if r > 0.0 { r } else { (b.1 - b.0).truncate().length() * 0.5 }.max(1e-9);
	each(a, v, |p, _| {
		warp(a, p, step, |q| {
			let d = (q - c).truncate();
			let u = (1.0 - d.length() / r).max(0.0);
			(d.rotate(Vec2::from_angle(angle * u * u * (3.0 - 2.0 * u))) + c.truncate()).extend(q.z)
		})
	});
}
pub fn pucker(a: &Args, v: &mut Vec<Piece>) {
	let k = a.f("amount");
	each(a, v, |p, _| {
		let Some(b) = piece_box(p) else { return };
		let c = mid(b);
		paths(p, |l| {
			for q in l.iter_mut() {
				let n = q.knots.len();
				if n < 2 {
					continue;
				}
				// straight pieces get handles to bend with
				for i in 0..q.segs() {
					let (x, y) = (q.knots[i].clone(), q.knots[(i + 1) % n].clone());
					if x.r == x.p && y.l == y.p {
						q.knots[i].r = x.p.lerp(y.p, 1.0 / 3.0);
						q.knots[(i + 1) % n].l = x.p.lerp(y.p, 2.0 / 3.0);
					}
				}
				for x in &mut q.knots {
					x.p = x.p.lerp(c, k);
					x.l = x.l.lerp(c, -k);
					x.r = x.r.lerp(c, -k);
				}
			}
		});
	});
}
pub fn merge(a: &Args, v: &mut Vec<Piece>) {
	let (op, lines, sep) = (Op::of(&a.s("mode")).unwrap_or(Op::Union), a.b("lines"), a.b("separate"));
	let area = |p: &mut Piece| {
		p.settle();
		let tol = boolean::extent(&p.s) * 2e-4;
		if lines { boolean::covered(&p.s, tol) } else { boolean::area_of(&p.s, tol) }
	};
	if sep {
		each(a, v, |p, _| {
			let c = area(p);
			p.s = boolean::shape(&c, &p.s, boolean::height(&p.s), 0.0);
		});
		return;
	}
	let at = v.iter().position(|p| a.wants(p));
	let (mut mine, rest) = split(a, v);
	*v = rest;
	let Some(at) = at else { return };
	let mut list: Vec<boolean::Contours> = mine.par_iter_mut().map(area).collect();
	let sum = if op == Op::Union {
		// neighbours first: far cheaper than adding one after the other
		while list.len() > 1 {
			list = list.par_chunks(2).map(|c| if c.len() == 2 { boolean::combine(&c[0], &c[1], op) } else { c[0].clone() }).collect();
		}
		list.pop().unwrap_or_default()
	} else {
		let mut it = list.into_iter();
		let first = it.next().unwrap_or_default();
		it.fold(first, |x, y| boolean::combine(&x, &y, op))
	};
	let first = &mine[0];
	let p = Piece { s: boolean::shape(&sum, &first.s, boolean::height(&first.s), 0.0), ..first.clone() };
	v.insert(at.min(v.len()), p);
}
/// Pins of the settings map.
pub fn read_pins(v: &Value) -> Vec<rig::Pin> {
	let one = |v: &Value| {
		let Value::Map(m) = v else { return None };
		let rest = m.get("rest")?.vec2();
		let angle = m.get("angle").filter(|a| a.numeric()).map(|a| a.f32());
		let p = rig::Pin { rest, to: m.get("at").map_or(rest, |a| a.vec2()), angle };
		(p.rest.is_finite() && p.to.is_finite()).then_some(p)
	};
	match v {
		Value::Map(m) => m.values().filter_map(one).collect(),
		Value::List(l) => l.iter().filter_map(one).collect(),
		_ => Vec::new(),
	}
}
pub fn pins(a: &Args, v: &mut Vec<Piece>) {
	let pins = read_pins(&a.value("pins"));
	if pins.iter().all(|p| p.rest == p.to && p.angle.is_none_or(|a| a == 0.0)) {
		return;
	}
	let step = step_of(a, v);
	let (mut dots, mut areas) = (Vec::new(), Vec::new());
	for p in v.iter_mut().filter(|p| a.wants(p)) {
		p.settle();
		if step > 0.0 {
			refine(&mut p.s, step);
		}
		dots.extend(p.s.points.iter().map(|p| p.truncate()));
		if p.s.fill {
			areas.extend(geo::contours(&p.s).map(|r| p.s.points[r].iter().map(|p| p.truncate()).collect::<Vec<_>>()));
		}
	}
	let Some(mut net) = rig::Puppet::new(&dots, &areas, a.i("cells").clamp(4, 80) as usize) else { return };
	net.solve(&pins, a.i("rounds").clamp(1, 500) as usize);
	let k = a.f("strength");
	each(a, v, |p, _| warp(a, p, 0.0, |q| q.lerp(net.at(q.truncate()).extend(q.z), k)));
}
fn corners(v: &Value) -> Vec<Vec2> {
	match v {
		Value::List(l) => l.iter().map(|p| p.vec2()).collect(),
		_ => Vec::new(),
	}
}
pub fn cage(a: &Args, v: &mut Vec<Piece>) {
	let (rest, now) = (corners(&a.value("rest")), corners(&a.value("points")));
	if rest.len() < 3 || rest.len() != now.len() || rest == now {
		return;
	}
	let (k, step) = (a.f("strength"), step_of(a, v));
	each(a, v, |p, _| {
		warp(a, p, step, |q| {
			let w = rig::mean_value(q.truncate(), &rest);
			let d = w.iter().zip(rest.iter().zip(&now)).fold(Vec2::ZERO, |o, (w, (r, n))| o + (*n - *r) * *w);
			q + (d * k).extend(0.0)
		})
	});
}
pub fn path_deform(a: &Args, v: &mut Vec<Piece>) {
	let Some(g) = guide(a.c, a.layer, a.object("object"), &a.s("path")) else { return };
	let Some(b) = extent(a, v) else { return };
	let (view, d) = (g.view(), g.view().distances());
	let total = d[d.len() - 1];
	let wide = (b.1.x - b.0.x).max(1e-9);
	let (off, k, step) = (a.f("offset") * total, a.f("strength"), step_of(a, v));
	let along = if a.b("stretch") { total / wide } else { 1.0 };
	each(a, v, |p, _| {
		warp(a, p, step, |q| {
			let x = (q.x - b.0.x) * along + off;
			let on = if g.closed { x.rem_euclid(total.max(1e-9)) } else { x.clamp(0.0, total) };
			let (at, t) = view.at(&d, on);
			let t2 = t.truncate().normalize_or(Vec2::X);
			// what sticks out at the ends goes on straight
			let to = at.truncate() + t2 * (x - on) * !g.closed as u8 as f32 + t2.perp() * q.y;
			q.lerp(to.extend(at.z + q.z), k)
		})
	});
}

pub fn animator(a: &Args, v: &mut Vec<Piece>) {
	let (by, mode, order, ease, seed) = (a.s("by"), a.s("mode"), a.s("order"), a.s("ease"), a.seed());
	let mine: Vec<usize> = (0..v.len()).filter(|i| a.wants(&v[*i])).collect();
	let count = mine.len();
	let (progress, overlap) = (a.f("progress"), a.f("overlap").clamp(0.0, 1.0));
	let (start, end, shift, soft) = (a.f("start"), a.f("end"), a.f("shift"), a.f("softness").max(1e-4));
	let (speed, spacing, amount) = (a.f("speed"), a.f("spacing"), a.f("amount"));
	let secs = (a.c.time / a.c.fps()) as f32;
	let (off, rot, scale, skew, opac, blur) = (a.v3("offset"), a.f("rotation"), a.v2("scale"), a.f("skew"), a.f("opacity"), a.f("blur"));
	let (tone, tint, anchor, ro, rr) = (a.color("color"), a.f("color_factor"), a.v2("anchor"), a.v3("random_offset"), a.f("random_rotation"));
	// random order: every unit draws a number, the rank decides
	let n0 = mine.iter().find_map(|i| unit(&v[*i].part, &by, 0, count)).map_or(1, |u| u.1);
	let mut rank: Vec<usize> = (0..n0).collect();
	if order == "random" {
		rank.sort_by(|x, y| geo::rand(*x as u32, seed).total_cmp(&geo::rand(*y as u32, seed)));
		let mut r = vec![0; n0];
		rank.iter().enumerate().for_each(|(i, x)| r[*x] = i);
		rank = r;
	}
	let mut place = vec![0; v.len()];
	mine.iter().enumerate().for_each(|(k, i)| place[*i] = k);
	each(a, v, |p, i| {
		let Some((u, n)) = (if by == "all" { Some((0, 1)) } else { unit(&p.part, &by, place[i], count) }) else { return };
		let half = (n as f32 - 1.0) * 0.5;
		// number in the queue and its length
		let (q, m) = match order.as_str() {
			"reverse" => ((n - 1 - u.min(n - 1)) as f32, n as f32),
			"center" => ((u as f32 - half).abs(), half + 1.0),
			"edges" => (half - (u as f32 - half).abs(), half + 1.0),
			"random" => (rank.get(u).copied().unwrap_or(u) as f32, n as f32),
			_ => (u as f32, n as f32),
		};
		let key = mix_seed(seed, u as u32 + 1);
		let e = match mode.as_str() {
			"range" => {
				let x = (q + 0.5) / m.max(1.0);
				let (s, e) = (start.min(end) + shift, start.max(end) + shift);
				let edge = |d: f32| (d / soft * 0.5 + 0.5).clamp(0.0, 1.0);
				let w = edge(x - s).min(edge(e - x));
				w * w * (3.0 - 2.0 * w)
			}
			"wave" => ((secs * speed - q * spacing) * TAU).sin(),
			"random" => geo::noise(secs * speed + 100.0 * geo::rand(3, key), key),
			_ => {
				let d = 1.0 / (1.0 + (m - 1.0).max(0.0) * (1.0 - overlap));
				let x = ((progress - q * (1.0 - overlap) * d) / d).clamp(0.0, 1.0);
				1.0 - curve(&ease, x)
			}
		} * amount;
		if e == 0.0 {
			return;
		}
		let pivot = match (p.part.letters, by.as_str()) {
			(0, _) => piece_box(p).map_or(Vec3::ZERO, |b| Vec3::new((b.0.x + b.1.x) * 0.5, (b.0.y + b.1.y) * 0.5, b.0.z)),
			(_, "word") => p.part.word_anchor,
			(_, "line" | "all") => p.part.line_anchor,
			_ => p.m.transform_point3(p.part.anchor),
		} + anchor.extend(0.0);
		let s = Vec2::ONE + (scale - 1.0) * e;
		let mut m = turn_scale((rot + (geo::rand(9, key) * 2.0 - 1.0) * rr) * e, s);
		if skew != 0.0 {
			m *= Mat4::from_cols(Vec4::X, Vec4::new((skew * e).clamp(-1.5, 1.5).tan(), 1.0, 0.0, 0.0), Vec4::Z, Vec4::W);
		}
		p.m = Mat4::from_translation((off + random3(5, key) * ro) * e) * about(pivot, m) * p.m;
		p.s.alpha *= (1.0 + (opac - 1.0) * e.abs()).clamp(0.0, 1.0);
		p.blur += blur * e.abs();
		if tint > 0.0 {
			recolor(&mut p.s, true, true, |c| c.xyz().lerp(tone.xyz(), (tint * e.abs()).min(1.0)).extend(c.w));
		}
	});
	v.retain(|p| p.s.alpha > 0.0);
}
