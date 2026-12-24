//! Painting colours that the vertices or the corners of a mesh keep.
use super::canvas::{Copy3, over, thick, thin};
use super::{Settings, What};
use crate::aim::{Aim, Dab};
use crate::pool::Pool;
use crate::shape::Shape;
use glam::{Vec3, Vec4, Vec4Swizzles};
use r3d_core::{AttrData, Buf, Domain, Mesh};
use r3d_geom::bvh::Points;
use std::sync::Arc;

pub struct Verts {
	pub shape: Arc<Shape>,
	pub name: String,
	pub domain: Domain,
	before: Buf<Vec4>,
	now: Vec<Vec4>,
	pool: Pool<Vec4>,
	/// per vertex: how much of the stroke lies there
	cover: Vec<f32>,
	tint: Vec<Vec3>,
	pub color: Vec4,
	free: Vec<f32>,
	dirty: Vec<u32>,
	marked: Vec<bool>,
	/// all vertices, to find the ones a clone brush copies from
	near: Option<Points>,
}
/// The colours of a mesh, white where it has none.
pub fn colors(m: &Mesh, name: &str) -> (Domain, Buf<Vec4>) {
	match m.attrs.get(name) {
		Some(a) if matches!(a.domain, Domain::Vertex | Domain::Corner) && a.data.len() == m.domain_len(a.domain) => match &a.data {
			AttrData::Vec4(b) => (a.domain, b.clone()),
			d => (a.domain, (0..d.len()).map(|i| d.get4(i).xyz().extend(1.0)).collect()),
		},
		_ => (Domain::Vertex, vec![Vec4::ONE; m.verts()].into()),
	}
}
impl Verts {
	pub fn set_free(&mut self, free: Vec<f32>) {
		self.free = free;
	}
	pub fn new(m: &Mesh, shape: Arc<Shape>, name: &str, color: Vec4, free: Vec<f32>) -> Verts {
		let (domain, before) = colors(m, name);
		let mut pool = Pool::default();
		if m.vec4s(name).is_some_and(|b| b.same(&before)) {
			pool.adopt(&before);
		} else {
			pool.touch_all();
		}
		let n = shape.verts();
		Verts { now: before.to_vec(), before, name: name.into(), domain, pool, cover: vec![0.0; n], tint: Vec::new(), color, free, dirty: Vec::new(), marked: vec![false; n], near: None, shape }
	}
	/// Places of a vertex in the array of colours.
	#[inline]
	fn each(&self, v: u32, mut f: impl FnMut(usize)) {
		if self.domain == Domain::Vertex { f(v as usize) } else { self.shape.rings.of(v).iter().for_each(|c| f(*c as usize)) }
	}
	fn mean(&self, v: u32, of: &[Vec4]) -> Vec4 {
		let (mut s, mut n) = (Vec4::ZERO, 0.0);
		self.each(v, |i| { s += thick(of[i]); n += 1.0 });
		if n > 0.0 { s / n } else { Vec4::ZERO }
	}
	#[inline]
	fn free(&self, v: u32) -> f32 {
		let f = if self.free.is_empty() { 1.0 } else { self.free[v as usize] };
		if self.shape.vert_hidden(v) { 0.0 } else { f }
	}
	fn leaves(&self, dabs: &[Dab]) -> Vec<u32> {
		let mut l = Vec::new();
		dabs.iter().for_each(|d| self.shape.near(d.c, d.r, false, &mut l));
		l.sort_unstable();
		l.dedup();
		l
	}
	fn mark(&mut self, v: u32) {
		if !std::mem::replace(&mut self.marked[v as usize], true) {
			self.dirty.push(v);
		}
	}
	pub fn dab(&mut self, aim: &Aim, dabs: &[Dab], add: bool, color: Option<&(dyn Fn(&Dab, Vec3) -> Vec4 + Sync)>) {
		let sh = self.shape.clone();
		let me = &*self;
		let l = sh.each(&self.leaves(dabs), |v| {
			let p = sh.pos[v as usize];
			let (mut c, mut t) = (me.cover[v as usize], me.tint.get(v as usize).copied().unwrap_or_default());
			let mut any = false;
			for d in dabs {
				let mut w = aim.weight(p, || sh.nrm[v as usize], d) * d.s * me.free(v);
				let k = if w > 0.0 { color.map(|f| f(d, p)) } else { None };
				w *= k.map_or(1.0, |k| k.w);
				if w <= 0.0 {
					continue;
				}
				any = true;
				let new = if add { c + (1.0 - c) * w.min(1.0) } else { c.max(w.min(1.0)) };
				if let Some(k) = k {
					t = if c <= 0.0 { k.xyz() } else { t.lerp(k.xyz(), (w / new).min(1.0)) };
				}
				c = new;
			}
			any.then_some((c, t))
		});
		if color.is_some() && self.tint.is_empty() {
			self.tint = vec![Vec3::ZERO; self.cover.len()];
		}
		for (v, (c, t)) in l {
			self.cover[v as usize] = c;
			if color.is_some() {
				self.tint[v as usize] = t;
			}
			self.mark(v);
		}
	}
	pub fn flood(&mut self, f: impl Fn(u32) -> Option<(f32, Option<Vec3>)>) {
		for v in 0..self.cover.len() as u32 {
			let Some((w, c)) = f(v) else { continue };
			self.cover[v as usize] = (w * self.free(v)).min(1.0);
			if let Some(c) = c {
				if self.tint.is_empty() {
					self.tint = vec![Vec3::ZERO; self.cover.len()];
				}
				self.tint[v as usize] = c;
			}
			self.mark(v);
		}
	}
	pub fn clear(&mut self) {
		for v in 0..self.cover.len() as u32 {
			if self.cover[v as usize] > 0.0 {
				self.cover[v as usize] = 0.0;
				self.mark(v);
			}
		}
	}
	fn rework(&mut self, aim: &Aim, dabs: &[Dab], f: impl Fn(&Verts, u32, &Dab) -> Option<Vec4> + Sync) {
		let sh = self.shape.clone();
		let me = &*self;
		let l = sh.each(&self.leaves(dabs), |v| {
			let mut out: Option<(f32, Vec4)> = None;
			for d in dabs {
				let w = (aim.weight(sh.pos[v as usize], || sh.nrm[v as usize], d) * d.s * me.free(v)).min(1.0);
				if w > 0.0 && let Some(c) = f(me, v, d) && out.is_none_or(|o| w > o.0) {
					out = Some((w, c));
				}
			}
			out
		});
		for (v, (w, c)) in l {
			let mut l = Vec::new();
			self.each(v, |i| l.push(i));
			for i in l {
				self.now[i] = thin(thick(self.now[i]).lerp(c, w));
				self.pool.touch(i);
			}
		}
	}
	pub fn soften(&mut self, aim: &Aim, dabs: &[Dab]) {
		self.rework(aim, dabs, |me, v, _| {
			let (mut s, mut n) = (me.mean(v, &me.now), 1.0);
			me.shape.around(v, |u| { s += me.mean(u, &me.now); n += 1.0 });
			Some(s / n)
		});
	}
	pub fn smear(&mut self, aim: &Aim, dabs: &[Dab]) {
		self.rework(aim, dabs, |me, v, d| {
			let len = d.step.length();
			if len <= 0.0 {
				return None;
			}
			let (dir, p) = (d.step / len, me.shape.pos[v as usize]);
			let (mut s, mut n, mut far) = (Vec4::ZERO, 0.0, 0.0f32);
			me.shape.around(v, |u| {
				let e = p - me.shape.pos[u as usize];
				let k = e.normalize_or_zero().dot(dir).max(0.0).powi(2);
				(s, n, far) = (s + me.mean(u, &me.now) * k, n + k, far.max(e.length()));
			});
			// as far as the brush went, but no farther than the next vertex
			(n > 1e-3).then(|| me.mean(v, &me.now).lerp(s / n, (len / far.max(1e-9)).min(1.0)))
		});
	}
	/// Bring the array up to date. Returns it when it is a new one.
	pub fn emit(&mut self, set: &Settings, clone: Option<Copy3>) -> Option<AttrData> {
		let clone = clone.filter(|_| set.brush == What::Clone);
		if clone.is_some() && self.near.is_none() {
			self.near = Some(Points::new(&self.shape.pos));
		}
		for v in std::mem::take(&mut self.dirty) {
			self.marked[v as usize] = false;
			let c = self.cover[v as usize];
			let source = clone.and_then(|k| self.near.as_ref()?.nearest(k.from + k.turn * (self.shape.pos[v as usize] - k.to), f32::MAX)).map(|h| thin(self.mean(h.0, &self.before)));
			let mut l = Vec::new();
			self.each(v, |i| l.push(i));
			for i in l {
				let b = self.before[i];
				self.now[i] = match set.brush {
					_ if c <= 0.0 => b,
					What::Erase => b.xyz().extend(b.w * (1.0 - c)),
					What::Clone => match source {
						Some(s) => over(b, s.xyz(), s.w * c, set.blend, set.lock_alpha),
						None => b,
					},
					_ => over(b, if self.tint.is_empty() { self.color.xyz() } else { self.tint[v as usize] }, c * self.color.w, set.blend, set.lock_alpha),
				};
				self.pool.touch(i);
			}
		}
		if !self.pool.changed() {
			return None;
		}
		let now = &self.now;
		Some(AttrData::Vec4(self.pool.publish(now.len(), |i| now[i])))
	}
	pub fn pick(&self, p: Vec3) -> Option<Vec4> {
		self.shape.nearest(p, false).map(|h| thin(self.mean(h.vert, &self.now)))
	}
	/// Vertices that hang together with the one at `p` and have about its colour.
	pub fn alike(&self, p: Vec3, tolerance: f32) -> Option<Vec<bool>> {
		let v = self.shape.nearest(p, false)?.vert;
		let want = self.mean(v, &self.now);
		let mut seen = vec![false; self.cover.len()];
		crate::sculpt::masks::flood(&self.shape, v, &mut seen, |u| (self.mean(u, &self.now) - want).abs().max_element() <= tolerance + 1e-6);
		Some(seen)
	}
}
