//! Masks: what a brush may touch, worked out from the mesh, and operations on the painted mask.
use super::brush::Settings;
use crate::shape::Shape;
use glam::Vec3;
use rayon::prelude::*;

/// Strength per vertex, found once at the beginning of a stroke.
pub fn auto(s: &Shape, set: &Settings, seeds: &[u32], face: u32) -> Vec<f32> {
	if !(set.auto_topology || set.auto_face_sets || set.auto_border || set.auto_set_border || set.auto_cavity != 0.0) {
		return Vec::new();
	}
	let n = s.verts();
	let mut a = vec![1.0f32; n];
	if set.auto_topology {
		let mut seen = vec![false; n];
		seeds.iter().for_each(|v| flood(s, *v, &mut seen, |_| true));
		a.iter_mut().zip(&seen).filter(|x| !x.1).for_each(|x| *x.0 = 0.0);
	}
	if set.auto_face_sets {
		let id = s.set_of(face);
		a.par_iter_mut().enumerate().with_min_len(4096).for_each(|(v, x)| {
			if !s.rings.of(v as u32).iter().any(|c| s.set_of(s.face_of(*c)) == id) {
				*x = 0.0;
			}
		});
	}
	let steps = set.auto_steps.clamp(1, 64);
	if set.auto_border {
		let from: Vec<u32> = (0..n as u32).filter(|v| s.border[*v as usize]).collect();
		fade(s, &from, steps, &mut a);
	}
	if set.auto_set_border {
		let from: Vec<u32> = (0..n as u32).into_par_iter().filter(|v| on_set_border(s, *v)).collect();
		fade(s, &from, steps, &mut a);
	}
	if set.auto_cavity != 0.0 {
		let k = set.auto_cavity.clamp(-1.0, 1.0);
		a.par_iter_mut().enumerate().with_min_len(4096).for_each(|(v, x)| {
			let c = (0.5 + cavity(s, v as u32) * 4.0 * k.signum()).clamp(0.0, 1.0);
			*x *= 1.0 + (c - 1.0) * k.abs();
		});
	}
	a
}
/// Nothing on the vertices `from`, all of it `steps` rows farther.
fn fade(s: &Shape, from: &[u32], steps: u32, a: &mut [f32]) {
	let mut row: Vec<u32> = vec![u32::MAX; a.len()];
	from.iter().for_each(|v| row[*v as usize] = 0);
	let mut edge = from.to_vec();
	for k in 1..steps {
		let mut next = Vec::new();
		for v in &edge {
			s.around(*v, |u| {
				if row[u as usize] == u32::MAX {
					row[u as usize] = k;
					next.push(u);
				}
			});
		}
		edge = next;
	}
	a.iter_mut().zip(&row).filter(|x| *x.1 < steps).for_each(|x| *x.0 *= *x.1 as f32 / steps as f32);
}
/// Everything that hangs together with `v` through vertices for which `ok` holds.
pub fn flood(s: &Shape, v: u32, seen: &mut [bool], ok: impl Fn(u32) -> bool) {
	if std::mem::replace(&mut seen[v as usize], true) {
		return;
	}
	let mut stack = vec![v];
	while let Some(v) = stack.pop() {
		s.around(v, |u| {
			if !seen[u as usize] && ok(u) {
				seen[u as usize] = true;
				stack.push(u);
			}
		});
	}
}
pub fn on_set_border(s: &Shape, v: u32) -> bool {
	let r = s.rings.of(v);
	r.first().is_some_and(|c| {
		let k = s.set_of(s.face_of(*c));
		r.iter().any(|c| s.set_of(s.face_of(*c)) != k)
	})
}
/// How deep a vertex lies between its neighbours: above 0 in a valley, below on a ridge.
pub fn cavity(s: &Shape, v: u32) -> f32 {
	let (mut sum, mut len, mut n) = (Vec3::ZERO, 0.0, 0);
	let p = s.pos[v as usize];
	s.around(v, |u| {
		let d = s.pos[u as usize] - p;
		sum += d;
		len += d.length();
		n += 1;
	});
	if n == 0 || len <= 0.0 { 0.0 } else { sum.dot(s.nrm[v as usize]) / len }
}
pub fn mean_of(s: &Shape, v: u32) -> f32 {
	let (mut sum, mut n) = (0.0, 0);
	s.around(v, |u| {
		sum += s.mask_at(u);
		n += 1;
	});
	if n == 0 { s.mask_at(v) } else { sum / n as f32 }
}
/// The mask after one round of `f(old, neighbours)`.
fn round(s: &Shape, m: &[f32], f: impl Fn(f32, &mut dyn Iterator<Item = f32>) -> f32 + Sync) -> Vec<f32> {
	(0..m.len() as u32)
		.into_par_iter()
		.with_min_len(4096)
		.map(|v| {
			let mut l = [0.0f32; 32];
			let mut n = 0;
			s.around(v, |u| {
				if n < l.len() {
					l[n] = m[u as usize];
					n += 1;
				}
			});
			f(m[v as usize], &mut l[..n].iter().copied())
		})
		.collect()
}
pub fn blur(s: &Shape, m: &[f32]) -> Vec<f32> {
	round(s, m, |o, l| {
		let (a, n) = l.fold((o, 1.0), |x, v| (x.0 + v, x.1 + 1.0));
		a / n
	})
}
pub fn grow(s: &Shape, m: &[f32]) -> Vec<f32> {
	round(s, m, |o, l| l.fold(o, f32::max))
}
pub fn shrink(s: &Shape, m: &[f32]) -> Vec<f32> {
	round(s, m, |o, l| l.fold(o, f32::min))
}
