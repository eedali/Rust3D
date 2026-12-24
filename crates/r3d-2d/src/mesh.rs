//! Drawings as triangles: for the 3D viewport, for path tracing, for conversion to a mesh object.
use crate::eval::{self, Ctx, Piece};
use crate::geo;
use crate::raster::encode::drawn;
use crate::raster::ink::{Ink, Tone};
use crate::raster::outline::{Dot, Style, outline};
use lyon_tessellation::path::Path as Outline;
use lyon_tessellation::{BuffersBuilder, FillOptions, FillRule as Rule, FillTessellator, FillVertex, VertexBuffers, math::point};
use parking_lot::Mutex;
use r3d_core::glam::{Mat3, Mat4, Vec2, Vec3, Vec4};
use r3d_core::{AttrData, CapStyle, DataRef, Document, Domain, Drawing, DrawingShading, FillRule, Id, JoinStyle, Material, Mesh, Modifier, Object, PaintKind, Stroke, attr};
use r3d_eval::World;
use r3d_geom::{Geometry, ModCtx};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

/// Triangles of one stroke in its own space.
#[derive(Default)]
pub struct Tess {
	/// tells it from all others; the same for equal ones that are made anew each time
	id: u64,
	p: Vec<Vec3>,
	c: Vec<Vec4>,
	t: Vec<[u32; 3]>,
	/// edges, and which of them each triangle has
	e: Vec<[u32; 2]>,
	te: Vec<[u32; 3]>,
}

fn fill(contours: &[Vec<Vec2>], rule: Rule, tol: f32) -> VertexBuffers<Vec2, u32> {
	let mut out = VertexBuffers::new();
	let mut b = Outline::builder();
	for c in contours.iter().filter(|c| c.len() > 2) {
		b.begin(point(c[0].x, c[0].y));
		c[1..].iter().for_each(|p| {
			b.line_to(point(p.x, p.y));
		});
		b.end(true);
	}
	let o = FillOptions::default().with_fill_rule(rule).with_tolerance(tol);
	// a failure leaves a hole in the picture, not a stopped program
	let _ = FillTessellator::new().tessellate_path(&b.build(), &o, &mut BuffersBuilder::new(&mut out, |v: FillVertex| Vec2::new(v.position().x, v.position().y)));
	out
}
impl Tess {
	fn add(&mut self, v: VertexBuffers<Vec2, u32>, z: f32, color: &dyn Fn(Vec2) -> Vec4) {
		let a = self.p.len() as u32;
		self.c.extend(v.vertices.iter().map(|p| color(*p)));
		self.p.extend(v.vertices.iter().map(|p| p.extend(z)));
		// all of them facing the viewer
		self.t.extend(v.indices.as_chunks::<3>().0.iter().map(|t| [a + t[0], a + t[1], a + t[2]]).filter_map(|t| {
			let q = |i: usize| self.p[t[i] as usize].truncate();
			let s = (q(1) - q(0)).perp_dot(q(2) - q(0));
			if s == 0.0 { None } else { Some(if s > 0.0 { t } else { [t[0], t[2], t[1]] }) }
		}));
	}
	/// One triangle, turned to the viewer.
	fn tri(&mut self, a: u32, b: u32, c: u32) {
		let q = |i: u32| self.p[i as usize].truncate();
		let s = (q(b) - q(a)).perp_dot(q(c) - q(a));
		if s != 0.0 {
			self.t.push(if s > 0.0 { [a, b, c] } else { [a, c, b] });
		}
	}
	fn dot(&mut self, p: Vec3, c: Vec4) -> u32 {
		self.p.push(p);
		self.c.push(c);
		self.p.len() as u32 - 1
	}
	fn bytes(&self) -> usize {
		self.p.len() * 28 + (self.t.len() + self.te.len()) * 12 + self.e.len() * 8 + 512
	}
	fn edges(mut self) -> Tess {
		let mut m: FxHashMap<[u32; 2], u32> = FxHashMap::with_capacity_and_hasher(self.t.len() * 2, Default::default());
		for t in &self.t {
			let mut k = |a: u32, b: u32| {
				let k = [a.min(b), a.max(b)];
				*m.entry(k).or_insert_with(|| {
					self.e.push(k);
					self.e.len() as u32 - 1
				})
			};
			self.te.push([k(t[0], t[1]), k(t[1], t[2]), k(t[2], t[0])]);
		}
		self
	}
}
/// A line as a band of triangles that may lie over each other: a hundred times quicker than its exact outline, and in the
/// viewport no different. Colours may change along it.
fn ribbon(s: &Stroke, l: &geo::LineRef, st: &Style, color: &dyn Fn(Vec2) -> Vec4, out: &mut Tess) {
	let paint = |i: usize| {
		let mut c = color(l.p[i].truncate());
		if let Some(v) = l.c.get(i) {
			c = c.truncate().lerp(v.truncate(), v.w).extend(c.w);
		}
		c.w *= l.a.get(i).copied().unwrap_or(1.0);
		c
	};
	// points on top of each other have no direction
	let mut dots: Vec<(Vec3, f32, Vec4)> = Vec::with_capacity(l.p.len());
	for (i, p) in l.p.iter().enumerate() {
		if dots.last().is_none_or(|q| q.0.truncate().distance_squared(p.truncate()) > st.tol * st.tol * 0.01) {
			dots.push((*p, s.width * 0.5 * l.width(i), paint(i)));
		}
	}
	let closed = l.closed && dots.len() > 2;
	if closed && dots[0].0.truncate().distance_squared(dots[dots.len() - 1].0.truncate()) <= st.tol * st.tol * 0.01 {
		dots.pop();
	}
	let n = dots.len();
	let Some(first) = dots.first().copied() else { return };
	// part of a circle round a point, from one direction by an angle
	let fan = |out: &mut Tess, (p, r, c): (Vec3, f32, Vec4), from: Vec2, turn: f32| {
		if r <= 0.0 {
			return;
		}
		let step = 2.0 * (1.0 - st.tol / r).clamp(0.0, 0.9999).acos();
		let k = ((turn.abs() / step.max(0.05)).ceil() as usize).clamp(if turn.abs() > 3.0 { 4 } else { 1 }, 64);
		let mid = out.dot(p, c);
		let at = |i: usize| p + (Vec2::from_angle(turn * i as f32 / k as f32).rotate(from) * r).extend(0.0);
		let mut a = out.dot(at(0), c);
		for i in 1..=k {
			let b = out.dot(at(i), c);
			out.tri(mid, a, b);
			a = b;
		}
	};
	if n == 1 {
		match st.start {
			CapStyle::Butt => {}
			CapStyle::Square => {
				let (p, r, c) = first;
				let q = [(-r, -r), (r, -r), (r, r), (-r, r)].map(|d| out.dot(p + Vec3::new(d.0, d.1, 0.0), c));
				out.tri(q[0], q[1], q[2]);
				out.tri(q[0], q[2], q[3]);
			}
			_ => fan(out, first, Vec2::X, std::f32::consts::TAU),
		}
		return;
	}
	let way = |i: usize| (dots[(i + 1) % n].0 - dots[i].0).truncate().normalize_or(Vec2::X);
	let pair = |out: &mut Tess, (p, _, c): (Vec3, f32, Vec4), side: Vec2| (out.dot(p - side.extend(0.0), c), out.dot(p + side.extend(0.0), c));
	// both sides at the beginning and the end of every piece
	let mut ends: Vec<[(u32, u32); 2]> = Vec::with_capacity(n);
	for i in 0..n {
		let d = dots[i];
		let (a, b) = (if i > 0 || closed { Some(way((i + n - 1) % n)) } else { None }, if i + 1 < n || closed { Some(way(i)) } else { None });
		match (a, b) {
			(Some(a), Some(b)) if a.dot(b) > 0.8 => {
				let t = (a + b).normalize_or(a);
				let e = pair(out, d, t.perp() * (d.1 / t.dot(b).max(0.5)));
				ends.push([e, e]);
			}
			(Some(a), Some(b)) => {
				let (e, f) = (pair(out, d, a.perp() * d.1), pair(out, d, b.perp() * d.1));
				let turn = a.perp_dot(b).atan2(a.dot(b));
				// the outer side is open
				let k = -turn.signum();
				let tip = (1.0 + a.dot(b)).max(1e-6);
				if st.join == JoinStyle::Round {
					fan(out, d, a.perp() * k, turn);
				} else {
					let (x, y) = if k > 0.0 { (e.1, f.1) } else { (e.0, f.0) };
					let mid = out.dot(d.0, d.2);
					if st.join == JoinStyle::Miter && 2.0 / tip <= st.miter * st.miter {
						let z = out.dot(d.0 + ((a.perp() + b.perp()) * (k * d.1 / tip)).extend(0.0), d.2);
						out.tri(mid, x, z);
						out.tri(mid, z, y);
					} else {
						out.tri(mid, x, y);
					}
				}
				ends.push([e, f]);
			}
			(a, b) => {
				let t = a.or(b).unwrap();
				let back = if b.is_some() { -t } else { t };
				let mut q = d;
				if st.start == CapStyle::Square {
					q.0 += (back * d.1).extend(0.0);
				} else if st.start == CapStyle::Round {
					fan(out, d, back.perp(), -std::f32::consts::PI);
				}
				let e = pair(out, q, t.perp() * d.1);
				ends.push([e, e]);
			}
		}
	}
	for i in 0..if closed { n } else { n - 1 } {
		let (a, b) = (ends[i][1], ends[(i + 1) % n][0]);
		out.t.extend([[a.0, b.0, b.1], [a.0, b.1, a.1]]);
	}
}
/// Colour of a paint at a place of the stroke, straight.
fn color_at(doc: &Document, p: &r3d_core::Paint, c: Vec4, b: (Vec2, Vec2), alpha: f32) -> Box<dyn Fn(Vec2) -> Vec4 + Send + Sync> {
	if p.kind == PaintKind::Solid {
		let c = c * Vec4::new(1.0, 1.0, 1.0, alpha);
		return Box::new(move |_| c);
	}
	// one pixel of the gradient, at a tiny scale round the place
	let ink = Ink::new(doc, p, c, &Tone { alpha, ..Default::default() }, &Mat3::from_scale(Vec2::splat(1.0 / 4096.0)), b);
	Box::new(move |q| {
		let mut o = [Vec4::ZERO];
		ink.fill((q.x * 4096.0) as i32, (q.y * 4096.0) as i32, &mut o);
		let c = o[0];
		if c.w > 0.0 { (c.truncate() / c.w).extend(c.w) } else { c }
	})
}
fn tessellate(doc: &Document, s: &Stroke, tol: f32, exact: bool) -> Tess {
	let mut out = Tess::default();
	let Some((lo, hi)) = geo::bounds(s) else { return out };
	let b = (lo.truncate(), hi.truncate());
	let z = (lo.z + hi.z) * 0.5;
	let flat = hi.z - lo.z <= (hi - lo).length() * 1e-4;
	if s.fill {
		let mut c = Vec::new();
		geo::each_line(s, tol, &mut |l| c.push(l.p.iter().map(|p| p.truncate()).collect()));
		let v = fill(&c, if s.fill_rule == FillRule::EvenOdd { Rule::EvenOdd } else { Rule::NonZero }, tol);
		out.add(v, z, &color_at(doc, &s.fill_paint, s.fill_color, b, s.alpha));
	}
	if !s.stroke || s.width <= 0.0 {
		return out;
	}
	let color = color_at(doc, &s.stroke_paint, s.stroke_color, b, s.alpha);
	let st = Style { start: s.cap, end: s.cap, join: s.join, miter: s.miter_limit.max(1.0), tol };
	let plain = exact && s.colors.is_empty() && s.opacity.is_empty() && flat;
	let mut pts: Vec<Vec2> = Vec::new();
	let mut ends: Vec<usize> = Vec::new();
	geo::each_line(s, tol, &mut |l| {
		drawn(s, l, &mut |l, _| {
			if plain {
				let mut d: Vec<Dot> = Vec::with_capacity(l.p.len());
				for (i, p) in l.p.iter().enumerate() {
					if d.last().is_none_or(|q| q.p.distance_squared(p.truncate()) > tol * tol * 0.01) {
						d.push(Dot { p: p.truncate(), r: s.width * 0.5 * l.width(i) });
					}
				}
				outline(&d, l.closed, &st, &mut pts, &mut ends);
				return;
			}
			ribbon(s, &l, &st, &color, &mut out);
		})
	});
	if !ends.is_empty() {
		let mut from = 0;
		let c: Vec<Vec<Vec2>> = ends.iter().map(|e| { let v = pts[from..*e].to_vec(); from = *e; v }).collect();
		// a hair above its own fill
		out.add(fill(&c, Rule::NonZero, tol), z + (hi - lo).length() * 2e-6, &color);
	}
	out
}

/// Triangles by the arrays they were made of; what is not used for a while goes when they take too much room.
#[derive(Default)]
struct Store {
	map: FxHashMap<u64, Kept>,
	round: u32,
	bytes: usize,
	limit: usize,
}
struct Kept {
	/// keeps the arrays alive, so that their addresses stay unique
	_s: Stroke,
	t: Arc<Tess>,
	used: u32,
}
/// Triangles made before are used again while the arrays of the stroke are the same.
fn cached(doc: &Document, s: &Stroke, tol: f32, exact: bool) -> Arc<Tess> {
	static KEPT: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);
	if s.points.len() < 8 {
		let mut t = tessellate(doc, s, tol, exact).edges();
		let mut h = FxHasher::default();
		(bytemuck::cast_slice::<Vec3, u8>(&t.p), bytemuck::cast_slice::<Vec4, u8>(&t.c), &t.t).hash(&mut h);
		t.id = h.finish();
		return Arc::new(t);
	}
	let mut h = FxHasher::default();
	(s.points.key(), s.points.len(), s.handles.key(), s.pressure.key(), s.opacity.key(), s.colors.key(), s.contours.key(), s.pressure.len(), s.opacity.len(), s.colors.len(), s.handles.len()).hash(&mut h);
	let bits = |v: f32| v.to_bits();
	(bits(s.width), s.cyclic, s.cap as u8, s.join as u8, bits(s.miter_limit), s.stroke, s.fill, s.fill_rule as u8, bits(s.alpha), bits(tol), exact).hash(&mut h);
	(bits(s.trim_start), bits(s.trim_end), bits(s.trim_offset), bits(s.dash_offset)).hash(&mut h);
	s.dash.iter().for_each(|d| bits(*d).hash(&mut h));
	for (c, p) in [(s.stroke_color, &s.stroke_paint), (s.fill_color, &s.fill_paint)] {
		c.to_array().map(bits).hash(&mut h);
		if p.kind != PaintKind::Solid {
			format!("{p:?}").hash(&mut h);
		}
	}
	let k = h.finish();
	{
		let mut m = KEPT.lock();
		let now = m.round;
		if let Some(x) = m.map.get_mut(&k) {
			x.used = now;
			return x.t.clone();
		}
	}
	static NEXT: AtomicU64 = AtomicU64::new(1);
	let t = Arc::new(Tess { id: NEXT.fetch_add(1, Ordering::Relaxed), ..tessellate(doc, s, tol, exact).edges() });
	let mut m = KEPT.lock();
	if m.bytes > m.limit {
		// what was not used since the last sweep
		let now = m.round;
		m.map.retain(|_, x| x.used == now);
		m.bytes = m.map.values().map(|x| x.t.bytes()).sum();
		(m.round, m.limit) = (now + 1, (m.bytes * 2).max(256 << 20));
	}
	let used = m.round;
	m.bytes += t.bytes();
	m.map.insert(k, Kept { _s: s.clone(), t: t.clone(), used });
	t
}

/// A stroke without points that are no numbers or lie beyond all reason; None if it is fine.
fn mend(s: &Stroke) -> Option<Stroke> {
	let ok = |p: &Vec3| p.abs().cmple(Vec3::splat(1e9)).all();
	if s.points.iter().all(ok) && s.handles.iter().flatten().all(|v| v.abs() <= 1e9) {
		return None;
	}
	let mut paths = geo::paths(s);
	for p in &mut paths {
		p.knots.retain(|k| ok(&k.p));
		p.knots.iter_mut().for_each(|k| (k.l, k.r) = (if ok(&k.l) { k.l } else { k.p }, if ok(&k.r) { k.r } else { k.p }));
	}
	let mut t = s.clone();
	geo::set_paths(&mut t, &paths);
	Some(t)
}
/// All that a drawing shows as one mesh with colours at the points (`Color`), places in the box as `UVMap` and the
/// material numbers of the strokes. Later strokes lie a hair in front of earlier ones.
pub fn build(c: &Ctx, name: &str) -> Mesh {
	made(c, name, false)
}
fn made(c: &Ctx, name: &str, quick: bool) -> Mesh {
	unless(c, name, quick, None).unwrap().0
}
/// The mesh and what tells it from others; None if that is still `old`.
/// `quick`: for the viewport, where lines may lie over themselves and ink needs no texture coordinates.
fn unless(c: &Ctx, name: &str, quick: bool, old: Option<u64>) -> Option<(Mesh, u64)> {
	let sheets = eval::sheets(c);
	let mended: Vec<Option<Piece>> = sheets.iter().flat_map(|s| s.pieces.iter().map(|p| mend(&p.s).map(|s| Piece { s, ..p.clone() }))).collect();
	let list: Vec<(Mat4, &Piece)> = sheets.iter().flat_map(|s| s.pieces.iter().map(move |p| (s.m * p.m, p))).zip(&mended).map(|((m, p), n)| (m, n.as_ref().unwrap_or(p))).collect();
	let size = list.iter().filter_map(|(m, p)| { let b = geo::bounds(&p.s)?; Some((m.transform_point3(b.0), m.transform_point3(b.1))) }).fold((Vec3::MAX, Vec3::MIN), |o, b| (o.0.min(b.0.min(b.1)), o.1.max(b.0.max(b.1))));
	// in steps of two: one longer line must not make all the others anew
	let step = |v: f32| v.max(1e-30).log2().floor().exp2();
	let whole = step(if size.0.x <= size.1.x { (size.1 - size.0).length() } else { 1.0 });
	let made: Vec<Arc<Tess>> = list.par_iter().map(|(m, p)| cached(c.doc, &p.s, step(whole * 1.5e-4 / geo::plane_scale(m).max(1e-9)), !quick)).collect();
	let bare = quick && c.drawing.shading == DrawingShading::Ink;
	let mut h = FxHasher::default();
	(list.len(), whole.to_bits(), bare).hash(&mut h);
	if !bare {
		[size.0, size.1].map(|v| v.to_array().map(f32::to_bits)).hash(&mut h);
	}
	c.drawing.materials.iter().for_each(|m: &Id<Material>| m.idx.hash(&mut h));
	for ((m, p), t) in list.iter().zip(&made) {
		(t.id, m.to_cols_array().map(f32::to_bits), p.s.material).hash(&mut h);
	}
	let key = h.finish();
	if old == Some(key) {
		return None;
	}
	let (np, nt, ne) = (made.iter().map(|t| t.p.len()).sum(), made.iter().map(|t| t.t.len()).sum::<usize>(), made.iter().map(|t| t.e.len()).sum());
	let (mut pos, mut col) = (vec![Vec3::ZERO; np], vec![Vec4::ZERO; np]);
	let (mut corners, mut sides, mut mat) = (vec![[0u32; 3]; nt], vec![[0u32; 3]; nt], vec![0i32; nt]);
	let mut edges = vec![[0u32; 2]; ne];
	let lift = whole * 1e-5;
	// every stroke writes its own part of the arrays
	let mut parts = Vec::with_capacity(list.len());
	{
		let (mut pos, mut col, mut corners, mut sides, mut mat, mut edges) = (&mut pos[..], &mut col[..], &mut corners[..], &mut sides[..], &mut mat[..], &mut edges[..]);
		let (mut a, mut k) = (0, 0);
		for ((m, p), t) in list.iter().zip(&made) {
			let (np, nt, ne) = (t.p.len(), t.t.len(), t.e.len());
			parts.push((*m, p.s.material.max(0), &**t, a, k, cut(&mut pos, np), cut(&mut col, np), cut(&mut corners, nt), cut(&mut sides, nt), cut(&mut mat, nt), cut(&mut edges, ne)));
			a += np as u32;
			k += ne as u32;
		}
	}
	parts.into_par_iter().enumerate().for_each(|(i, (m, slot, t, a, k, pos, col, corners, sides, mat, edges))| {
		let up = Vec3::Z * (i as f32 * lift).min(whole * 0.01);
		// mirrored pieces keep their front
		let flip = m.x_axis.truncate().cross(m.y_axis.truncate()).z < 0.0;
		pos.iter_mut().zip(&t.p).for_each(|(o, p)| *o = m.transform_point3(*p) + up);
		col.copy_from_slice(&t.c);
		corners.iter_mut().zip(&t.t).for_each(|(o, t)| *o = if flip { [a + t[0], a + t[2], a + t[1]] } else { t.map(|x| a + x) });
		sides.iter_mut().zip(&t.te).for_each(|(o, t)| *o = if flip { [k + t[2], k + t[1], k + t[0]] } else { t.map(|x| k + x) });
		edges.iter_mut().zip(&t.e).for_each(|(o, e)| *o = e.map(|x| a + x));
		mat.fill(slot);
	});
	let corners = corners.into_flattened();
	let span = (size.1 - size.0).max(Vec3::splat(1e-9));
	let uv: Vec<Vec2> = if bare { Vec::new() } else { corners.par_iter().map(|i| ((pos[*i as usize] - size.0) / span).truncate()).collect() };
	let offsets: Vec<u32> = (0..=nt as u32).into_par_iter().map(|i| i * 3).collect();
	let mut mesh = Mesh { name: name.into(), positions: pos.into(), face_offsets: offsets.into(), corner_verts: corners.into(), edges: edges.into(), corner_edges: sides.into_flattened().into(), ..Default::default() };
	mesh.set_attr(attr::COLOR, Domain::Vertex, AttrData::Vec4(col.into()));
	if !bare {
		mesh.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
	} else {
		// ink takes no light, so nobody has to work out how its surface turns
		mesh.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1; nt].into()));
	}
	if mat.iter().any(|m| *m != 0) {
		mesh.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(mat.into()));
	}
	mesh.materials = c.drawing.materials.clone();
	Some((mesh, key))
}
fn cut<'a, T>(v: &mut &'a mut [T], n: usize) -> &'a mut [T] {
	v.split_off_mut(..n).unwrap()
}
/// Is a drawing part of the 3D scene, or is it painted over the picture?
fn solid(d: &Drawing, render: bool) -> bool {
	!d.screen_space && (d.shading == DrawingShading::Surface || !render)
}
fn is_ours(m: &Modifier) -> bool {
	crate::modify::known(&m.kind)
}

/// What a drawing without anything live in it depends on: itself and which of its frames show. None for others.
fn still(c: &Ctx, stamp: u64) -> Option<u64> {
	let mut h = FxHasher::default();
	stamp.hash(&mut h);
	for l in &c.drawing.layers {
		if !l.modifiers.is_empty() || l.follow != Id::NONE {
			return None;
		}
		let at = eval::drawing_at(l, crate::modify::time(c, l));
		at.map(|(i, k)| (i, k.to_bits())).hash(&mut h);
		let Some((i, k)) = at else { continue };
		let live = |s: &Stroke| !s.modifiers.is_empty() || (!s.kind.is_empty() && crate::shape::def(&s.kind).is_none_or(|d| d.category != "shape" || d.id == "text")) || s.fill_paint.kind == PaintKind::Image || s.stroke_paint.kind == PaintKind::Image;
		if l.frames[i..(i + 1 + (k > 0.0) as usize).min(l.frames.len())].iter().any(|f| f.strokes.iter().any(live)) {
			return None;
		}
	}
	Some(h.finish())
}

type Last = FxHashMap<(u32, bool), (Option<u64>, u64, Mesh)>;
/// For `r3d_eval::register_converter_at`.
pub fn convert(doc: &Document, r: DataRef, o: &r3d_eval::Options) -> Option<Geometry> {
	static LAST: LazyLock<Mutex<Last>> = LazyLock::new(Default::default);
	let d = doc.drawings.get(r.id::<Drawing>()?)?;
	if !solid(d, o.render) {
		return Some(Geometry::default());
	}
	let c = Ctx { render: o.render, ..Ctx::new(doc, d, o.time) };
	// large hand-drawn pictures are not made again while other things move
	let now = still(&c, doc.stamp_of(r));
	if now.is_some()
		&& let Some(old) = LAST.lock().get(&(r.idx, o.render)).filter(|x| x.0 == now)
	{
		return Some(old.2.clone().into());
	}
	let key = (r.idx, o.render);
	let old = LAST.lock().get(&key).map(|x| x.1);
	let Some((m, k)) = unless(&c, &d.name, !o.render, old) else {
		// the same picture as before: the same arrays, so nobody has to upload them again
		let mut last = LAST.lock();
		return match last.get_mut(&key).filter(|x| Some(x.1) == old) {
			Some(x) => {
				x.0 = now;
				Some(x.2.clone().into())
			}
			// somebody else put another moment there meanwhile
			None => Some(made(&c, &d.name, !o.render).into()),
		};
	};
	let mut last = LAST.lock();
	if last.len() > 256 {
		last.clear();
	}
	last.insert(key, (now, k, m.clone()));
	Some(m.into())
}
/// What a drawing modifier does in the stack of an object: the last of them makes the mesh with all of them.
pub fn on_object(c: &ModCtx, g: Geometry) -> anyhow::Result<Geometry> {
	let Some(o) = c.doc.objects.get(c.object) else { return Ok(g) };
	let Some(d) = o.data_id::<Drawing>().and_then(|d| c.doc.drawings.get(d)) else {
		anyhow::bail!("'{}' works on drawings, and '{}' is not one", c.def.label, o.name);
	};
	let on = |m: &&Modifier| is_ours(m) && if c.render { m.show_render } else { m.show_viewport };
	let last = o.modifiers.iter().rfind(on);
	if !solid(d, c.render) || last.is_none_or(|m| m.kind != c.def.id || m.params != *c.params) {
		return Ok(g);
	}
	let world = World::new(c.doc);
	let x = Ctx { object: c.object, world: Some(&world), render: c.render, ..Ctx::new(c.doc, d, c.time) };
	Ok(made(&x, &d.name, !c.render).into())
}
/// Mesh of a drawing as an object shows it, with its modifiers.
pub fn of_object(doc: &Document, id: Id<Object>, time: f64) -> Option<Mesh> {
	let o = doc.objects.get(id)?;
	let d = doc.drawings.get(o.data_id::<Drawing>()?)?;
	let world = World::new(doc);
	Some(build(&Ctx { object: id, world: Some(&world), ..Ctx::new(doc, d, time) }, &o.name))
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::{DrawingFrame, DrawingLayer, PropMap};
	fn area(m: &Mesh) -> f32 {
		let (t, _) = m.tris();
		t.iter().map(|t| { let p = |i: usize| m.positions[m.corner_verts[t[i] as usize] as usize].truncate(); (p(1) - p(0)).perp_dot(p(2) - p(0)) * 0.5 }).sum()
	}
	#[test]
	fn meshes_cover_the_area_of_the_strokes() {
		let shape = |kind: &str, set: PropMap| Stroke { kind: kind.into(), params: set, fill: true, stroke: false, ..Default::default() };
		let line = Stroke { points: vec![Vec3::ZERO, Vec3::X * 2.0, Vec3::new(2.0, 1.0, 0.0)].into(), width: 0.1, join: r3d_core::JoinStyle::Miter, cap: r3d_core::CapStyle::Butt, ..Default::default() };
		for (s, want) in [(shape("ellipse", PropMap::new()), std::f32::consts::PI * 0.25), (shape("ring", PropMap::new()), std::f32::consts::PI * 0.25 * 0.64), (line, 0.3)] {
			let d = Drawing { layers: vec![DrawingLayer { frames: vec![DrawingFrame { strokes: vec![s].into(), ..Default::default() }], ..Default::default() }], ..Default::default() };
			let doc = Document::new();
			let m = build(&Ctx::new(&doc, &d, 0.0), "m");
			assert_eq!(m.check(), Ok(()));
			assert!((area(&m) - want).abs() < 2e-3 * want.max(1.0), "{} {want}", area(&m));
		}
	}
	#[test]
	fn surfaces_are_made_again_only_when_they_change() {
		crate::init();
		let mut doc = Document::new();
		let stroke = |x: f32| Stroke { points: vec![Vec3::ZERO, Vec3::X * x].into(), width: 0.1, ..Default::default() };
		let frame = |frame: i32, x: f32| DrawingFrame { frame, strokes: vec![stroke(x)].into(), ..Default::default() };
		let d = doc.add(Drawing { layers: vec![DrawingLayer { frames: vec![frame(1, 1.0), frame(10, 2.0)], ..Default::default() }], ..Default::default() });
		let o = doc.spawn(Object::new("D", Some(d.into())), None);
		let cube = doc.spawn(Object::new("Other", None), None);
		let e = r3d_eval::Evaluator::default();
		let at = |doc: &Document, time: f64| e.mesh_at(doc, &World::new(doc), o, &r3d_eval::Options { time, render: false, aspect: 1.0, camera: Id::NONE }).unwrap();
		let wide = |t: &r3d_geom::TriMesh| t.src.positions.iter().fold(f32::MIN, |m, p| m.max(p.x));
		let a = at(&doc, 1.0);
		assert!(Arc::ptr_eq(&a, &at(&doc, 5.0)));
		doc.objects.get_mut(cube).unwrap().location.x = 3.0;
		assert!(Arc::ptr_eq(&a, &at(&doc, 5.0)));
		assert!((wide(&at(&doc, 12.0)) - 2.05).abs() < 1e-3);
		// a layer that follows something else sees it move, at the same time
		doc.drawings.get_mut(d).unwrap().layers[0].follow = cube;
		assert!((wide(&at(&doc, 1.0)) - 4.05).abs() < 1e-3);
		doc.objects.get_mut(cube).unwrap().location.x = 5.0;
		assert!((wide(&at(&doc, 1.0)) - 6.05).abs() < 1e-3);
	}
	/// The quick bands of the viewport cover what the exact outlines cover.
	#[test]
	fn bands_cover_the_same() {
		let zig: Vec<Vec3> = [(0.0, 0.0), (1.0, 0.2), (0.3, 0.6), (1.0, 1.0), (0.98, 1.05), (0.2, 1.1)].map(|p| Vec3::new(p.0, p.1, 0.0)).to_vec();
		let hit = |m: &Mesh, q: Vec2| {
			let p = |i: u32| m.positions[i as usize].truncate();
			m.corner_verts.as_chunks::<3>().0.iter().any(|t| { let (a, b, c) = (p(t[0]), p(t[1]), p(t[2])); (b - a).perp_dot(q - a) >= 0.0 && (c - b).perp_dot(q - b) >= 0.0 && (a - c).perp_dot(q - c) >= 0.0 })
		};
		for join in [JoinStyle::Round, JoinStyle::Bevel, JoinStyle::Miter] {
			for cap in [CapStyle::Round, CapStyle::Butt, CapStyle::Square] {
				for cyclic in [false, true] {
					let s = Stroke { points: zig.clone().into(), width: 0.16, join, cap, cyclic, ..Default::default() };
					let mut doc = Document::new();
					let d = Drawing { layers: vec![DrawingLayer { frames: vec![DrawingFrame { strokes: vec![s].into(), ..Default::default() }], ..Default::default() }], ..Default::default() };
					let d = doc.add(d);
					let c = Ctx::new(&doc, doc.drawings.get(d).unwrap(), 0.0);
					let (a, b) = (made(&c, "a", false), made(&c, "b", true));
					assert_eq!((a.check(), b.check()), (Ok(()), Ok(())));
					let n = 90;
					let grid = |i: usize| Vec2::new((i % n) as f32, (i / n) as f32) * (1.7 / n as f32) - 0.3;
					let bad = (0..n * n).filter(|i| hit(&a, grid(*i)) != hit(&b, grid(*i))).count();
					assert!(bad <= 6, "{join:?} {cap:?} {cyclic}: {bad} of {}", n * n);
				}
			}
		}
	}
}
