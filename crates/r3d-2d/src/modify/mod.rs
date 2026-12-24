//! Modifiers of drawings: functions from strokes to strokes. The same ones work on a stroke (path operators, text
//! animators), on a layer and on an object.
mod lineart;
mod list;
pub mod ops;

use crate::eval::{Ctx, Part, Piece, layer_matrix};
use crate::geo::{self, Knot, Path};
use r3d_core::commands::wild;
use r3d_core::defs::Def;
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::{Curve, DrawingLayer, Id, Modifier, Object, PropMap, Stroke, Value};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock};

/// The modifier that draws the lines of 3D things.
pub const LINE_ART: &str = "draw_line_art";
pub type Fun = fn(&Args, &mut Vec<Piece>);
static TABLE: LazyLock<FxHashMap<String, (Arc<Def>, Fun)>> = LazyLock::new(|| list::table().into_iter().map(|(d, f)| (d.id.clone(), (Arc::new(d), f))).collect());

/// Definitions of all modifiers of drawings.
pub fn definitions() -> Vec<Arc<Def>> {
	let mut v: Vec<_> = TABLE.values().map(|x| x.0.clone()).collect();
	v.sort_by(|a, b| a.id.cmp(&b.id));
	v
}
pub fn known(kind: &str) -> bool {
	TABLE.contains_key(kind)
}

/// What a modifier may look at.
pub struct Args<'a> {
	pub c: &'a Ctx<'a>,
	pub def: Arc<Def>,
	pub params: &'a PropMap,
	pub layer: &'a DrawingLayer,
}
impl Args<'_> {
	pub fn value(&self, n: &str) -> Value {
		self.def.get(self.params, n)
	}
	pub fn f(&self, n: &str) -> f32 {
		let v = self.value(n).f32();
		if v.is_finite() { v } else { 0.0 }
	}
	pub fn i(&self, n: &str) -> i64 {
		self.value(n).as_i64().unwrap_or(0)
	}
	pub fn b(&self, n: &str) -> bool {
		self.value(n).as_bool().unwrap_or(false)
	}
	pub fn s(&self, n: &str) -> String {
		self.value(n).as_str().unwrap_or_default().to_string()
	}
	pub fn v2(&self, n: &str) -> Vec2 {
		let v = self.value(n).vec2();
		if v.is_finite() { v } else { Vec2::ZERO }
	}
	pub fn v3(&self, n: &str) -> Vec3 {
		let v = self.value(n).vec3();
		if v.is_finite() { v } else { Vec3::ZERO }
	}
	pub fn color(&self, n: &str) -> Vec4 {
		self.value(n).vec4()
	}
	pub fn object(&self, n: &str) -> Option<Id<Object>> {
		self.value(n).as_ref()?.id::<Object>().filter(|o| self.c.doc.objects.get(*o).is_some())
	}
	/// From the space of an object to that of the layer.
	pub fn from_object(&self, o: Id<Object>) -> Mat4 {
		let here = if self.c.object == Id::NONE { Mat4::IDENTITY } else { self.c.matrix(self.c.object) };
		(here * layer_matrix(self.c, self.layer)).inverse() * self.c.matrix(o)
	}
	/// Is this piece one the filters let through?
	pub fn wants(&self, p: &Piece) -> bool {
		let m = self.i("material");
		if m >= 0 && p.s.material as i64 != m {
			return false;
		}
		let n = self.s("strokes");
		n.is_empty() || n.split(',').any(|n| wild(n.trim(), &p.s.name))
	}
	/// How much each point takes part: weights of the named group.
	pub fn weights(&self, s: &Stroke) -> Option<Vec<f32>> {
		let g = self.s("group");
		if g.is_empty() {
			return None;
		}
		let inv = self.b("invert");
		let n = s.points.len();
		let w = s.groups.get(&g).filter(|w| w.len() == n);
		Some((0..n).map(|i| w.map_or(0.0, |w| w[i])).map(|w| if inv { 1.0 - w } else { w }).collect())
	}
	pub fn seed(&self) -> u32 {
		self.i("seed") as u32
	}
}

/// Apply a stack to pieces in the space of a layer.
pub fn run(c: &Ctx, list: &[Modifier], l: &DrawingLayer, v: &mut Vec<Piece>) {
	for m in list {
		if v.is_empty() && !makes(m) || !(if c.render { m.show_render } else { m.show_viewport }) {
			continue;
		}
		let Some((def, f)) = TABLE.get(&m.kind) else { continue };
		let a = Args { c, def: def.clone(), params: &m.params, layer: l };
		let on = a.s("layer");
		if on.is_empty() || on.split(',').any(|n| wild(n.trim(), &l.name)) {
			f(&a, v);
		}
	}
}
/// Does it make strokes where there are none?
pub fn makes(m: &Modifier) -> bool {
	m.kind == LINE_ART
}
/// The scene time a layer is looked at, after its own time modifiers and those of the object.
pub fn time(c: &Ctx, l: &DrawingLayer) -> f64 {
	let mut t = c.time;
	let own = c.doc.objects.get(c.object).map_or(&[][..], |o| &o.modifiers[..]);
	for m in own.iter().chain(&l.modifiers).filter(|m| m.kind == "draw_time" && if c.render { m.show_render } else { m.show_viewport }) {
		let a = Args { c, def: TABLE["draw_time"].0.clone(), params: &m.params, layer: l };
		let on = a.s("layer");
		if on.is_empty() || on.split(',').any(|n| wild(n.trim(), &l.name)) {
			t = ops::retime(&a, t);
		}
	}
	t
}

// ---- helpers shared by the operators

/// Every piece by itself, many of them side by side.
fn each(a: &Args, v: &mut [Piece], f: impl Fn(&mut Piece, usize) + Sync) {
	let go = |(i, p): (usize, &mut Piece)| {
		if a.wants(p) {
			f(p, i)
		}
	};
	if v.len() > 64 { v.par_iter_mut().enumerate().for_each(go) } else { v.iter_mut().enumerate().for_each(go) }
}
/// Work on the paths of a piece, in the space of the layer.
fn paths(p: &mut Piece, f: impl FnOnce(&mut Vec<Path>)) {
	p.settle();
	let mut l = geo::paths(&p.s);
	f(&mut l);
	let closed = p.s.cyclic;
	geo::set_paths(&mut p.s, &l);
	if l.is_empty() {
		p.s.cyclic = closed;
	}
}
/// Move points by a function of place, weighted by the group.
fn warp(a: &Args, p: &mut Piece, detail: f32, f: impl Fn(Vec3) -> Vec3) {
	p.settle();
	if detail > 0.0 {
		refine(&mut p.s, detail);
	}
	let Some(w) = a.weights(&p.s) else {
		geo::map_points(&mut p.s, f);
		return;
	};
	let mut l = geo::paths(&p.s);
	for (k, w) in l.iter_mut().flat_map(|l| &mut l.knots).zip(w) {
		k.map(|q| q.lerp(f(q), w));
	}
	geo::set_paths(&mut p.s, &l);
}
/// Points close enough to bend smoothly: none farther apart than `step`.
fn refine(s: &mut Stroke, step: f32) {
	let long = |s: &Stroke| geo::contours(s).any(|r| s.points[r.clone()].windows(2).any(|w| w[0].distance_squared(w[1]) > step * step) || (s.cyclic && r.len() > 1 && s.points[r.start].distance_squared(s.points[r.end - 1]) > step * step));
	if s.handles.is_empty() && !long(s) {
		return;
	}
	let mut l = geo::paths(s);
	for p in &mut l {
		*p = dense(&p.flat(step * 0.02), step);
	}
	geo::set_paths(s, &l);
}
/// Extra knots on long straight pieces.
fn dense(p: &Path, step: f32) -> Path {
	let mut out: Vec<Knot> = Vec::with_capacity(p.knots.len());
	for i in 0..p.segs() {
		let (a, b) = p.seg(i);
		let n = (a.p.distance(b.p) / step).ceil().clamp(1.0, 4096.0) as usize;
		out.extend((0..n).map(|k| if k == 0 { a.clone() } else { a.mix(b, k as f32 / n as f32) }));
	}
	if !p.closed {
		out.extend(p.knots.last().cloned());
	}
	Path { knots: out, closed: p.closed }
}
/// Box round the wanted pieces, in the space of the layer.
fn extent(a: &Args, v: &[Piece]) -> Option<(Vec3, Vec3)> {
	v.iter().filter(|p| a.wants(p)).filter_map(piece_box).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}
pub(crate) fn piece_box(p: &Piece) -> Option<(Vec3, Vec3)> {
	let (a, b) = geo::bounds(&p.s)?;
	let q = [Vec3::new(a.x, a.y, a.z), Vec3::new(b.x, a.y, a.z), Vec3::new(a.x, b.y, b.z), Vec3::new(b.x, b.y, b.z)].map(|q| p.m.transform_point3(q));
	Some(q.iter().fold((q[0], q[0]), |o, q| (o.0.min(*q), o.1.max(*q))))
}
/// Longest distance between points so that warps look smooth: a share of the size of everything warped.
fn step_of(a: &Args, v: &[Piece]) -> f32 {
	let d = a.f("detail");
	if d < 1.0 { 0.0 } else { extent(a, v).map_or(0.0, |b| (b.1 - b.0).max_element() / d) }
}
fn fade_fill(s: &mut Stroke, k: f32) {
	s.fill_color.w *= k;
	s.fill_paint.stops.iter_mut().for_each(|x| x.color.w *= k);
}
/// All colours of a stroke through a function (straight colours with alpha).
fn recolor(s: &mut Stroke, line: bool, fill: bool, f: impl Fn(Vec4) -> Vec4) {
	if line {
		s.stroke_color = f(s.stroke_color);
		s.stroke_paint.stops.iter_mut().for_each(|x| x.color = f(x.color));
		if !s.colors.is_empty() {
			s.colors = s.colors.iter().map(|c| f(*c)).collect();
		}
	}
	if fill {
		s.fill_color = f(s.fill_color);
		s.fill_paint.stops.iter_mut().for_each(|x| x.color = f(x.color));
	}
}
/// Length of all lines of a piece, in the space of the layer.
fn length(p: &Piece) -> f32 {
	let mut l = 0.0;
	geo::each_line(&p.s, crate::boolean::extent(&p.s) * 1e-3, &mut |x| l += x.length());
	l * geo::plane_scale(&p.m)
}
/// Number of the letter, word or line a piece is, and how many there are.
fn unit(p: &Part, by: &str, i: usize, n: usize) -> Option<(usize, usize)> {
	if p.letters == 0 || by == "stroke" {
		return Some((i, n));
	}
	if p.letters == u32::MAX && by != "line" {
		return None;
	}
	let (a, b) = match by {
		"word" => (p.word, p.words),
		"line" => (p.line, p.lines),
		_ => (p.letter, p.letters),
	};
	Some((a as usize, b.max(1) as usize))
}

/// A line to follow, in the space of the layer: a stroke of the same drawing by name, or a curve or drawing object.
pub fn guide(c: &Ctx, l: &DrawingLayer, object: Option<Id<Object>>, path: &str) -> Option<geo::Line> {
	let to = |o: Id<Object>| {
		let here = if c.object == Id::NONE { Mat4::IDENTITY } else { c.matrix(c.object) };
		(here * layer_matrix(c, l)).inverse() * c.matrix(o)
	};
	let first = |s: &Stroke, m: Mat4| {
		let s = crate::eval::plain(Piece::new(crate::shape::bake(s), 0));
		let tol = crate::boolean::extent(&s) * 2e-4;
		let mut l = geo::lines(&s, tol).into_iter().next()?;
		l.p.iter_mut().for_each(|p| *p = m.transform_point3(*p));
		Some(l)
	};
	if let Some(o) = object {
		let x = c.doc.objects.get(o)?;
		if let Some(d) = x.data_id::<r3d_core::Drawing>().and_then(|d| c.doc.drawings.get(d)) {
			return d.layers.iter().find_map(|k| {
				let s = crate::eval::strokes_at(k, c.time);
				let s = s.iter().find(|s| path.is_empty() || s.name == path)?;
				first(s, to(o) * layer_matrix(&Ctx { drawing: d, object: o, ..*c }, k))
			});
		}
		let curve = x.data_id::<Curve>().and_then(|k| c.doc.curves.get(k))?;
		return first(&from_spline(curve.splines.first()?), to(o));
	}
	if path.is_empty() {
		return None;
	}
	c.drawing.layers.iter().find_map(|k| {
		let s = crate::eval::strokes_at(k, c.time);
		let s = s.iter().find(|s| s.name == path)?;
		first(s, layer_matrix(c, l).inverse() * layer_matrix(c, k))
	})
}
/// A spline of a curve object as a stroke.
pub fn from_spline(k: &r3d_core::Spline) -> Stroke {
	use r3d_core::SplineKind::*;
	let mut p = Path { closed: k.cyclic, knots: k.points.iter().map(|q| Knot { w: q.radius, ..Knot::new(q.co) }).collect() };
	match k.kind {
		Poly => {}
		Bezier => p.knots.iter_mut().zip(&k.points).for_each(|(k, q)| (k.l, k.r) = (q.left, q.right)),
		CatmullRom => p.auto_handles(),
		Nurbs => p = nurbs(k),
	}
	let mut s = Stroke::default();
	geo::set_paths(&mut s, &[p]);
	s.cyclic = k.cyclic;
	s
}
/// Points on a rational B-spline (de Boor), ends pinned when the spline says so.
fn nurbs(k: &r3d_core::Spline) -> Path {
	let n = k.points.len();
	let order = (k.order.max(2) as usize).min(n.max(2));
	if n < 2 {
		return Path::new(k.points.iter().map(|p| p.co), false);
	}
	let deg = order - 1;
	let ctrl: Vec<Vec4> = (0..if k.cyclic { n + deg } else { n }).map(|i| &k.points[i % n]).map(|p| (p.co * p.weight).extend(p.weight)).collect();
	let m = ctrl.len();
	let knots: Vec<f32> = (0..m + order)
		.map(|i| if k.cyclic || !k.endpoint { i as f32 } else { (i.max(deg).min(m) - deg) as f32 })
		.collect();
	let (a, b) = (knots[deg], knots[m]);
	let count = (n * k.resolution.clamp(1, 64) as usize).max(2);
	let at = |t: f32| {
		let s = knots.partition_point(|x| *x <= t).clamp(deg + 1, m) - 1;
		let mut d: Vec<Vec4> = (0..=deg).map(|j| ctrl[s + j - deg]).collect();
		for r in 1..=deg {
			for j in (r..=deg).rev() {
				let i = s + j - deg;
				let den = knots[i + order - r] - knots[i];
				let u = if den > 0.0 { (t - knots[i]) / den } else { 0.0 };
				d[j] = d[j - 1].lerp(d[j], u);
			}
		}
		d[deg].truncate() / d[deg].w.max(1e-9)
	};
	Path::new((0..count + !k.cyclic as usize).map(|i| at(a + (b - a) * i as f32 / count as f32)), k.cyclic)
}
