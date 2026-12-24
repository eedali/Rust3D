//! From evaluated strokes to edges in pixels: curves are bent as finely as the picture needs, lines get their width
//! after projection, and what lies behind the camera is cut away.
use super::View;
use super::ink::{Ink, Tone};
use super::list::{Bead, Chunk, Form, Item, Rect};
use super::outline::{Dot, Style, outline};
use crate::eval::Piece;
use crate::geo::{self, Line, LineRef};
use r3d_core::glam::{Mat3, Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::{Document, PaintKind, Stroke};
use rayon::prelude::*;

/// Largest distance of a polyline from the curve, in pixels.
pub const TOLERANCE: f32 = 0.08;

/// How the pieces of a layer get onto the screen.
#[derive(Clone, Copy)]
pub struct Setup<'a> {
	pub doc: &'a Document,
	pub view: &'a View,
	/// layer to world
	pub m: Mat4,
	pub tone: Tone,
	/// compare with what is there
	pub test: bool,
	pub flat_lines: bool,
	/// extra width in pixels: outlines of what is selected
	pub widen: f32,
	/// what has to be painted; may be larger than the picture
	pub clip: Rect,
}

pub fn encode(p: &[Piece], c: &Setup) -> Vec<Chunk> {
	if p.len() < 64 {
		let mut e = Encoder::new(c);
		p.iter().for_each(|p| e.piece(p));
		return vec![e.out];
	}
	p.par_chunks(p.len().div_ceil(64).max(32))
		.map(|p| {
			let mut e = Encoder::new(c);
			p.iter().for_each(|p| e.piece(p));
			e.out
		})
		.collect()
}

struct Encoder<'a> {
	c: &'a Setup<'a>,
	out: Chunk,
	pts: Vec<Vec2>,
	ends: Vec<usize>,
	dots: Vec<Dot>,
	clip: Vec<Vec4>,
}
/// A point on its way to the screen.
#[derive(Clone, Copy)]
struct Far {
	c: Vec4,
	w: f32,
}
fn ahead(c: Vec4) -> f32 {
	(c.w - c.z).min(c.w - 1e-6)
}

impl<'a> Encoder<'a> {
	fn new(c: &'a Setup<'a>) -> Self {
		Encoder { c, out: Chunk::default(), pts: Vec::new(), ends: Vec::new(), dots: Vec::new(), clip: Vec::new() }
	}
	fn piece(&mut self, p: &Piece) {
		let s = &p.s;
		if !s.visible || s.alpha <= 0.0 || s.points.is_empty() {
			return;
		}
		let (Some((lo, hi)), v) = (geo::bounds(s), self.c.view) else { return };
		let m = self.c.m * p.m;
		let mvp = v.view_projection * m;
		if !mvp.is_finite() {
			return;
		}
		// nearest corner decides how fine curves have to be; a box off the screen is skipped
		let (mut near, mut a, mut b, mut cut) = (f32::MAX, Vec2::splat(f32::MAX), Vec2::splat(f32::MIN), false);
		for i in 0..8 {
			let q = mvp * Vec3::new([lo.x, hi.x][i & 1], [lo.y, hi.y][i >> 1 & 1], [lo.z, hi.z][i >> 2]).extend(1.0);
			if ahead(q) <= 0.0 {
				cut = true;
				continue;
			}
			near = near.min(q.w);
			let q = v.to_pixel(q).truncate();
			(a, b) = (a.min(q), b.max(q));
		}
		if near == f32::MAX && cut {
			return;
		}
		if cut {
			near = near.min(1e-2 * near.max(1.0));
		}
		let grow = geo::plane_scale(&m);
		let px = v.scale / near.max(1e-6);
		// widest point of the line, in pixels
		let line = s.stroke && (s.width > 0.0 || self.c.widen > 0.0);
		let fat = if line { s.width * 0.5 * grow * px * s.pressure.iter().fold(1.0f32, |m, w| m.max(*w)) * s.miter_limit.max(1.5) + self.c.widen + 1.0 } else { 0.0 };
		let at = if cut { self.c.clip } else { Rect::of(a - fat, b + fat) };
		if at.and(&self.c.clip).empty() {
			return;
		}
		let tol = TOLERANCE / (px * grow.max(m.x_axis.xyz().length()).max(m.y_axis.xyz().length())).max(1e-12);
		let tone = Tone { alpha: self.c.tone.alpha * s.alpha, ..self.c.tone };
		let flat = hi.z - lo.z <= 1e-5 * (hi - lo).length().max(1e-6);
		let depth = if self.c.test { self.plane(s, &mvp, (lo + hi) * 0.5, flat) } else { None };
		let paper = if s.fill_paint.kind != PaintKind::Solid || s.stroke_paint.kind != PaintKind::Solid { self.paper(&mvp, (lo.z + hi.z) * 0.5) } else { None };
		let ink = |me: &Self, p: &r3d_core::Paint, c: Vec4| {
			let b = if p.kind == PaintKind::Solid { (Vec2::ZERO, Vec2::ZERO) } else { geo::tight(s).map_or((Vec2::ZERO, Vec2::ZERO), |b| (b.0.truncate(), b.1.truncate())) };
			match &paper {
				Some(m) => Ink::new(me.c.doc, p, c, &tone, m, b),
				None => Ink::Solid(tone.apply(c)),
			}
		};
		if s.fill && (s.fill_color.w > 0.0 || s.fill_paint.kind != PaintKind::Solid) {
			let first = self.out.edges.len();
			let part = s.trim_start > 0.0 || s.trim_end < 1.0;
			geo::each_line(s, tol, &mut |l| {
				// a trimmed line fills what is drawn so far only when it is not closed
				if part && !l.closed && l.p.len() > 2 {
					let d = l.distances();
					let n = d[d.len() - 1];
					let c = l.cut(&d, s.trim_start.clamp(0.0, 1.0) * n, s.trim_end.clamp(0.0, 1.0) * n);
					self.polygon(&mvp, &c.p);
				} else {
					self.polygon(&mvp, l.p);
				}
			});
			let i = ink(self, &s.fill_paint, s.fill_color);
			self.finish(first, s.fill_rule, i, depth);
		}
		if line {
			let varies = s.colors.len() == s.points.len() || s.opacity.len() == s.points.len() || s.hardness < 1.0;
			let ink = ink(self, &s.stroke_paint, s.stroke_color);
			// a line of gradient ink cannot have colours along the way as well
			let soft = varies && matches!(ink, Ink::Solid(_));
			let first = self.out.edges.len();
			let (scale, widen) = (s.width * 0.5 * grow * v.scale, self.c.widen);
			let mut each = |l: LineRef, open: (bool, bool)| {
				if soft {
					self.beads(s, &mvp, l, &tone, scale, open, flat);
				} else if self.c.flat_lines && widen == 0.0 {
					self.flat_line(s, &mvp, l, tol, open);
				} else {
					self.line(s, &mvp, l, scale, open);
				}
			};
			geo::each_line(s, tol, &mut |l| drawn(s, l, &mut each));
			if !soft {
				self.finish(first, r3d_core::FillRule::NonZero, ink, depth);
			}
		}
	}
	/// Pixels to the plane of the shape at height z.
	fn paper(&self, mvp: &Mat4, z: f32) -> Option<Mat3> {
		let (w, h) = (self.c.view.width as f32 * 0.5, self.c.view.height as f32 * 0.5);
		let o = mvp.w_axis + mvp.z_axis * z;
		let col = |v: Vec4| Vec3::new(v.x * w + v.w * w, v.w * h - v.y * h, v.w);
		let m = Mat3::from_cols(col(mvp.x_axis), col(mvp.y_axis), col(o));
		(m.determinant().abs() > 1e-20).then(|| m.inverse())
	}
	/// Clip depth over the screen of the plane a stroke lies in.
	fn plane(&self, s: &Stroke, mvp: &Mat4, mid: Vec3, flat: bool) -> Option<Vec3> {
		let (o, x, y) = if flat || s.points.len() < 3 {
			(mid, mid + Vec3::X, mid + Vec3::Y)
		} else {
			// Newell's normal
			let mut n = Vec3::ZERO;
			let p = &s.points;
			for i in 0..p.len() {
				n += (p[i] - mid).cross(p[(i + 1) % p.len()] - mid);
			}
			let n = n.normalize_or(Vec3::Z);
			let x = n.any_orthonormal_vector();
			(mid, mid + x, mid + n.cross(x))
		};
		let v = self.c.view;
		let q = [o, x, y].map(|p| *mvp * p.extend(1.0));
		// depth is linear on the screen: solve in clip space, where nothing can be behind the camera
		let (w, h) = (v.width as f32 * 0.5, v.height as f32 * 0.5);
		let r = q.map(|c| Vec3::new((c.x + c.w) * w, (c.w - c.y) * h, c.w));
		let m = Mat3::from_cols(r[0], r[1] - r[0], r[2] - r[0]).transpose();
		if m.determinant().abs() < 1e-12 {
			let c = q[0];
			return Some(Vec3::new(0.0, 0.0, c.z / c.w.max(1e-6)));
		}
		let z = Vec3::new(q[0].z, q[1].z - q[0].z, q[2].z - q[0].z);
		Some(m.inverse() * z).filter(|z| z.is_finite())
	}
	fn polygon(&mut self, mvp: &Mat4, p: &[Vec3]) {
		if p.len() < 3 {
			return;
		}
		let v = self.c.view;
		self.clip.clear();
		self.clip.extend(p.iter().map(|p| *mvp * p.extend(1.0)));
		if self.clip.iter().any(|c| ahead(*c) <= 0.0) {
			let old = std::mem::take(&mut self.clip);
			for i in 0..old.len() {
				let (a, b) = (old[i], old[(i + 1) % old.len()]);
				let (da, db) = (ahead(a), ahead(b));
				if da > 0.0 {
					self.clip.push(a);
				}
				if (da > 0.0) != (db > 0.0) {
					self.clip.push(a.lerp(b, (da / (da - db)).clamp(0.0, 1.0)));
				}
			}
			self.clip.retain(|c| c.w > 1e-7);
		}
		let n = self.clip.len();
		if n < 3 {
			return;
		}
		let first = v.to_pixel(self.clip[0]);
		let mut a = first;
		for i in 1..=n {
			let b = if i == n { first } else { v.to_pixel(self.clip[i]) };
			self.out.edges.push([a.x, a.y, b.x, b.y]);
			a = b;
		}
	}
	/// The parts of a line before the camera, as points in clip space.
	fn visible(&mut self, mvp: &Mat4, l: LineRef, f: &mut dyn FnMut(&mut Self, &[Far], bool, (bool, bool))) {
		let q: Vec<Far> = l.p.iter().enumerate().map(|(i, p)| Far { c: *mvp * p.extend(1.0), w: l.width(i) }).collect();
		if q.iter().all(|q| ahead(q.c) > 0.0) {
			f(self, &q, l.closed, (true, true));
			return;
		}
		let n = q.len();
		let mut run: Vec<Far> = Vec::new();
		let mut head = true;
		for i in 0..l.segs() {
			let (a, b) = (q[i], q[(i + 1) % n]);
			let (da, db) = (ahead(a.c), ahead(b.c));
			let cut = || {
				let t = (da / (da - db)).clamp(0.0, 1.0);
				Far { c: a.c.lerp(b.c, t), w: a.w + (b.w - a.w) * t }
			};
			if da > 0.0 {
				run.push(a);
			}
			if (da > 0.0) != (db > 0.0) {
				run.push(cut());
				if db <= 0.0 {
					f(self, &run, false, (head, false));
					run.clear();
				}
				head = false;
			}
		}
		if !l.closed && n > 0 && ahead(q[n - 1].c) > 0.0 {
			run.push(q[n - 1]);
		}
		if !run.is_empty() {
			f(self, &run, false, (head, !l.closed));
		}
	}
	fn style(&self, s: &Stroke, open: (bool, bool)) -> Style {
		let cap = |on: bool| if on { s.cap } else { r3d_core::CapStyle::Butt };
		Style { start: cap(open.0), end: cap(open.1), join: s.join, miter: s.miter_limit.max(1.0), tol: TOLERANCE }
	}
	/// A line whose width faces the camera.
	fn line(&mut self, s: &Stroke, mvp: &Mat4, l: LineRef, scale: f32, open: (bool, bool)) {
		let widen = self.c.widen;
		self.visible(mvp, l, &mut |me, q, closed, ends| {
			let v = me.c.view;
			me.dots.clear();
			for (i, f) in q.iter().enumerate() {
				let d = Dot { p: v.to_pixel(f.c).truncate(), r: (scale * f.w / f.c.w).max(0.0) + widen };
				// points closer than the eye can tell apart only cost time
				let near = me.dots.last().is_some_and(|o: &Dot| o.p.distance_squared(d.p) < 0.0025 && (o.r - d.r).abs() < 0.05);
				if !near {
					me.dots.push(d);
				} else if i + 1 == q.len() && me.dots.len() > 1 && !closed {
					*me.dots.last_mut().unwrap() = d;
				}
			}
			if closed && me.dots.len() > 1 && me.dots[0].p.distance_squared(me.dots[me.dots.len() - 1].p) < 0.0025 {
				me.dots.pop();
			}
			let st = me.style(s, (open.0 && ends.0, open.1 && ends.1));
			me.pts.clear();
			me.ends.clear();
			outline(&me.dots, closed, &st, &mut me.pts, &mut me.ends);
			let mut a = 0;
			for &e in &me.ends {
				let mut p = me.pts[e - 1];
				for q in &me.pts[a..e] {
					me.out.edges.push([p.x, p.y, q.x, q.y]);
					p = *q;
				}
				a = e;
			}
		});
	}
	/// A line that lies in the drawing plane: gets its outline there and is then projected like a filled shape.
	fn flat_line(&mut self, s: &Stroke, mvp: &Mat4, l: LineRef, tol: f32, open: (bool, bool)) {
		let r = s.width * 0.5;
		let mut dots: Vec<Dot> = Vec::with_capacity(l.p.len());
		for (i, p) in l.p.iter().enumerate() {
			let d = Dot { p: p.truncate(), r: r * l.width(i) };
			if dots.last().is_none_or(|o| o.p.distance_squared(d.p) > tol * tol * 0.25) {
				dots.push(d);
			}
		}
		if l.closed && dots.len() > 1 && dots[0].p.distance_squared(dots[dots.len() - 1].p) < tol * tol * 0.25 {
			dots.pop();
		}
		let (mut pts, mut ends) = (Vec::new(), Vec::new());
		outline(&dots, l.closed, &Style { tol, ..self.style(s, open) }, &mut pts, &mut ends);
		let z = l.p.first().map_or(0.0, |p| p.z);
		let mut a = 0;
		for e in ends {
			let p: Vec<Vec3> = pts[a..e].iter().map(|p| p.extend(z)).collect();
			self.polygon(mvp, &p);
			a = e;
		}
	}
	fn beads(&mut self, s: &Stroke, mvp: &Mat4, l: LineRef, tone: &Tone, scale: f32, open: (bool, bool), _flat: bool) {
		// colours travel with the points: pack them where `visible` carries the width
		let col: Vec<Vec4> = (0..l.p.len())
			.map(|i| {
				let mut c = s.stroke_color;
				if let Some(v) = l.c.get(i) {
					// vertex colours lie over the stroke colour, their alpha tells how thickly
					c = c.xyz().lerp(v.xyz(), v.w.clamp(0.0, 1.0)).extend(c.w);
				}
				c.w *= l.a.get(i).copied().unwrap_or(1.0).clamp(0.0, 1.0);
				tone.apply(c)
			})
			.collect();
		let n = l.p.len();
		let index = Line { p: l.p.to_vec(), w: (0..n).map(|i| i as f32).collect(), closed: l.closed, ..Default::default() };
		let (test, clip) = (self.c.test, self.c.clip);
		self.visible(mvp, index.view(), &mut |me, q, closed, ends| {
			let v = me.c.view;
			let first = me.out.beads.len();
			let (mut lo, mut hi) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
			for f in q {
				let i = (f.w.max(0.0) as usize).min(n - 1);
				let (j, t) = ((i + 1).min(n - 1), f.w - i as f32);
				let w = l.width(i) + (l.width(j) - l.width(i)) * t;
				let p = v.to_pixel(f.c);
				let r = (scale * w / f.c.w).max(0.0) + me.c.widen;
				(lo, hi) = (lo.min(p.truncate() - r - 1.0), hi.max(p.truncate() + r + 1.0));
				me.out.beads.push(Bead { p: p.truncate(), r, z: p.z, c: col[i].lerp(col[j], t) });
			}
			let at = Rect::of(lo, hi).and(&clip);
			if at.empty() || q.is_empty() {
				me.out.beads.truncate(first);
				return;
			}
			let butt = s.cap != r3d_core::CapStyle::Round;
			let form = Form::Beads {
				list: (first as u32, me.out.beads.len() as u32),
				closed,
				hardness: s.hardness,
				flat_start: butt && open.0 || !ends.0,
				flat_end: butt && open.1 || !ends.1,
			};
			me.out.items.push(Item { at, form, ink: Ink::Solid(Vec4::ONE), depth: test.then_some(Vec3::ZERO) });
		});
	}
	/// Close an item: its box comes from the edges themselves.
	fn finish(&mut self, first: usize, rule: r3d_core::FillRule, ink: Ink, depth: Option<Vec3>) {
		let (mut a, mut b) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
		for e in &self.out.edges[first..] {
			a = a.min(Vec2::new(e[0].min(e[2]), e[1].min(e[3])));
			b = b.max(Vec2::new(e[0].max(e[2]), e[1].max(e[3])));
		}
		if !(a.is_finite() && b.is_finite()) || matches!(ink, Ink::Solid(c) if c == Vec4::ZERO) {
			self.out.edges.truncate(first);
			return;
		}
		let clip = self.c.clip;
		self.out.area(first, Rect::of(a, b), &clip, rule, ink, depth);
	}
}

/// The parts of a line that trimming and dashing leave. `f` also hears whether the start and the end get their caps.
pub fn drawn(s: &Stroke, l: LineRef, f: &mut dyn FnMut(LineRef, (bool, bool))) {
	let trimmed = s.trim_start > 0.0 || s.trim_end < 1.0 || (s.trim_offset != 0.0 && l.closed);
	let dashed = s.dash.iter().sum::<f32>() > 1e-9 && s.dash.iter().all(|d| *d >= 0.0);
	if (!trimmed && !dashed) || l.p.len() < 2 {
		f(l, (true, true));
		return;
	}
	let d = l.distances();
	let n = d[d.len() - 1];
	if n <= 0.0 {
		f(l, (true, true));
		return;
	}
	// up to two parts: a closed line may be cut across its start
	let mut parts: Vec<Line> = Vec::new();
	if trimmed {
		let (a, b) = (s.trim_start.min(s.trim_end), s.trim_start.max(s.trim_end));
		if b - a >= 1.0 {
			parts.push(l.to_line());
		} else if b > a {
			let o = if l.closed { s.trim_offset.rem_euclid(1.0) } else { s.trim_offset };
			let (a, b) = (a + o, b + o);
			if !l.closed {
				parts.push(l.cut(&d, a.clamp(0.0, 1.0) * n, b.clamp(0.0, 1.0) * n));
			} else if a >= 1.0 {
				parts.push(l.cut(&d, (a - 1.0) * n, (b - 1.0) * n));
			} else if b <= 1.0 {
				parts.push(l.cut(&d, a * n, b * n));
			} else {
				let mut p = l.cut(&d, a * n, n);
				let q = l.cut(&d, 0.0, (b - 1.0) * n);
				p.p.extend(&q.p[1.min(q.p.len())..]);
				p.w.extend(&q.w[1.min(q.w.len())..]);
				p.a.extend(&q.a[1.min(q.a.len())..]);
				p.c.extend(&q.c[1.min(q.c.len())..]);
				parts.push(p);
			}
		}
	} else {
		parts.push(l.to_line());
	}
	for p in parts.iter().filter(|p| !p.p.is_empty()) {
		if !dashed {
			f(p.view(), (true, true));
			continue;
		}
		let v = p.view();
		let d = v.distances();
		let n = d[d.len() - 1];
		let cycle: f32 = s.dash.iter().sum::<f32>() * if s.dash.len() % 2 == 1 { 2.0 } else { 1.0 };
		// too fine to see, and too many to draw
		if n / cycle > 20000.0 {
			f(v, (true, true));
			continue;
		}
		let mut at = -s.dash_offset.rem_euclid(cycle);
		let mut i = 0;
		while at < n {
			let len = s.dash[i % s.dash.len()];
			if i % 2 == 0 && at + len >= 0.0 && (len > 0.0 || s.cap != r3d_core::CapStyle::Butt) {
				let (a, b) = (at.max(0.0), (at + len).min(n));
				if b >= a {
					f(v.cut(&d, a, b).view(), (true, true));
				}
			}
			at += len;
			i += 1;
		}
	}
}
