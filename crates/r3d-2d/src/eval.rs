//! What a drawing looks like at one time: live shapes made into points, text into letters, tweens, loops and cues
//! resolved, modifiers run. Painter, mesh maker and exporters all start from here.
use crate::raster::View;
use crate::{modify, shape, tween};
use r3d_core::glam::{Mat4, Quat, Vec2, Vec3};
use r3d_core::reflect::Reflect;
use r3d_core::{Document, Drawing, DrawingLayer, Id, LoopMode, Material, Object, Paint, PaintKind, Stroke};
use r3d_eval::World;
use rayon::prelude::*;
use std::borrow::Cow;

/// What the evaluation may look at.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
	/// with the animation of `time` applied
	pub doc: &'a Document,
	pub drawing: &'a Drawing,
	/// the object that shows the drawing, when there is one
	pub object: Id<Object>,
	pub time: f64,
	pub world: Option<&'a World>,
	/// for things locked to the picture: callouts
	pub view: Option<&'a View>,
	/// can a point in the world be seen? For callouts that fade behind things.
	pub sees: Option<&'a (dyn Fn(Vec3) -> f32 + Sync)>,
	/// for the final picture: modifiers may be switched for either
	pub render: bool,
}
impl<'a> Ctx<'a> {
	pub fn new(doc: &'a Document, drawing: &'a Drawing, time: f64) -> Ctx<'a> {
		Ctx { doc, drawing, object: Id::NONE, time, world: None, view: None, sees: None, render: true }
	}
	pub fn matrix(&self, o: Id<Object>) -> Mat4 {
		self.world.map_or_else(|| self.doc.world_matrix(o), |w| w.matrix(o))
	}
	pub fn fps(&self) -> f64 {
		self.doc.active_scene().fps.max(0.01)
	}
}

/// Which letter, word and line a piece of text is, so that animators can take them apart.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Part {
	pub letter: u32,
	pub word: u32,
	pub line: u32,
	/// how many there are; 0 = not text, `u32::MAX` = part of a text but not a letter
	pub letters: u32,
	pub words: u32,
	pub lines: u32,
	/// middle of the letter on the base line, in the space of the piece
	pub anchor: Vec3,
	/// middles of the word and the line in the space of the layer, before anything moved them
	pub word_anchor: Vec3,
	pub line_anchor: Vec3,
}
/// One painted thing: a stroke with its own placement.
#[derive(Clone, Debug)]
pub struct Piece {
	pub s: Stroke,
	pub m: Mat4,
	/// blur of this piece alone, in units
	pub blur: f32,
	pub part: Part,
	/// number of the stroke it came from
	pub from: u32,
}
impl Piece {
	pub fn new(mut s: Stroke, from: u32) -> Piece {
		let m = placement(&s);
		(s.location, s.rotation, s.scale, s.pivot) = (Vec3::ZERO, 0.0, Vec2::ONE, Vec3::ZERO);
		Piece { s, m, blur: 0.0, part: Part::default(), from }
	}
	/// Move the points themselves, so that what changes points sees them where they are.
	pub fn settle(&mut self) {
		if self.m != Mat4::IDENTITY {
			let m = std::mem::replace(&mut self.m, Mat4::IDENTITY);
			self.part.anchor = m.transform_point3(self.part.anchor);
			transform(&mut self.s, &m);
		}
	}
}
/// The own transform of a stroke.
pub fn placement(s: &Stroke) -> Mat4 {
	if s.location == Vec3::ZERO && s.rotation == 0.0 && s.scale == Vec2::ONE {
		return Mat4::IDENTITY;
	}
	Mat4::from_translation(s.location + s.pivot) * Mat4::from_scale_rotation_translation(s.scale.extend(1.0), Quat::from_rotation_z(s.rotation), Vec3::ZERO) * Mat4::from_translation(-s.pivot)
}
/// Turn gradient handles given as shares of the box into places.
pub fn absolute(s: &mut Stroke) {
	let on = |p: &Paint| p.relative && p.kind != PaintKind::Solid;
	if !on(&s.fill_paint) && !on(&s.stroke_paint) {
		return;
	}
	if let Some((a, b)) = crate::geo::tight(s) {
		absolute_in(s, (a.truncate(), b.truncate()));
	}
}
pub fn absolute_in(s: &mut Stroke, b: (Vec2, Vec2)) {
	for p in [&mut s.fill_paint, &mut s.stroke_paint] {
		if p.relative && p.kind != PaintKind::Solid {
			let f = |v: Vec2| b.0 + v * (b.1 - b.0);
			(p.start, p.end, p.side, p.relative) = (f(p.start), f(p.end), p.side * (b.1 - b.0), false);
		}
	}
}
/// Points, widths and gradient handles of a stroke through a matrix.
pub fn transform(s: &mut Stroke, m: &Mat4) {
	let k = crate::geo::plane_scale(m);
	absolute(s);
	for p in [&mut s.fill_paint, &mut s.stroke_paint] {
		if p.kind == PaintKind::Solid {
			continue;
		}
		let f = |v: Vec2| m.transform_point3(v.extend(0.0)).truncate();
		let d = |v: Vec2| m.transform_vector3(v.extend(0.0)).truncate();
		let x = p.end - p.start;
		let side = if p.side != Vec2::ZERO {
			d(p.side)
		} else {
			// it has to be told as soon as it is no longer square
			let (is, square) = (d(x.perp()), d(x).perp());
			if p.kind == PaintKind::Image || (is - square).length() <= 1e-4 * square.length() { Vec2::ZERO } else { is }
		};
		(p.start, p.end, p.side) = (f(p.start), f(p.end), side);
	}
	crate::geo::map_points(s, |p| m.transform_point3(p));
	s.width *= k;
	s.dash.iter_mut().for_each(|d| *d *= k);
	s.dash_offset *= k;
}

/// The frame of a layer's own time line that shows at scene time `t`.
pub fn layer_time(l: &DrawingLayer, t: f64) -> f64 {
	if l.use_time {
		return l.time as f64;
	}
	let first = l.frames.first().map_or(0.0, |f| f.frame as f64);
	let mut u = t - l.time_offset as f64;
	if l.time_scale != 1.0 {
		u = first + (u - first) * l.time_scale as f64;
	}
	if l.time_loop != LoopMode::None {
		let (a, b) = loop_range(l);
		let len = b - a;
		if len > 0.0 && u >= a {
			u = match l.time_loop {
				LoopMode::Loop => a + (u - a).rem_euclid(len),
				_ => {
					// there and back; the turning frames are not shown twice
					let n = (2.0 * (len - 1.0)).max(1.0);
					let k = (u - a).rem_euclid(n);
					a + if k > len - 1.0 { n - k } else { k }
				}
			};
		}
	}
	u
}
/// First frame of the loop and the one after its last.
pub fn loop_range(l: &DrawingLayer) -> (f64, f64) {
	if l.loop_end > l.loop_start {
		return (l.loop_start as f64, l.loop_end as f64);
	}
	let n = l.frames.len();
	let Some(first) = l.frames.first() else { return (0.0, 0.0) };
	let last = l.frames[n - 1].frame as f64;
	// the last drawing is held as long as the one before it
	let hold = if n > 1 { last - l.frames[n - 2].frame as f64 } else { 1.0 };
	(first.frame as f64, last + hold)
}
/// Number of the drawing shown at a time of the layer, and how far it has changed into the next.
pub fn drawing_at(l: &DrawingLayer, t: f64) -> Option<(usize, f32)> {
	let u = layer_time(l, t);
	let cue = l.cues.iter().filter(|c| c.frame as f64 <= u + 1e-6).max_by(|a, b| a.frame.total_cmp(&b.frame));
	if let Some(i) = cue.and_then(|c| l.frames.iter().position(|f| f.name == c.name)) {
		return Some((i, 0.0));
	}
	let i = l.frames.partition_point(|f| f.frame as f64 <= u + 1e-6).checked_sub(1)?;
	let f = &l.frames[i];
	let k = match l.frames.get(i + 1) {
		Some(n) if f.tween != r3d_core::Interp::Constant => tween::ease(f.tween, f.easing, ((u - f.frame as f64) / (n.frame - f.frame).max(1) as f64).clamp(0.0, 1.0) as f32),
		_ => 0.0,
	};
	Some((i, k))
}
/// The strokes of a layer at a scene time, before shapes and modifiers.
pub fn strokes_at(l: &DrawingLayer, t: f64) -> Cow<'_, [Stroke]> {
	match drawing_at(l, t) {
		None => Cow::Borrowed(&[]),
		Some((i, 0.0)) => Cow::Borrowed(&l.frames[i].strokes[..]),
		Some((i, k)) => Cow::Owned(tween::between(&l.frames[i].strokes, &l.frames[i + 1].strokes, k)),
	}
}

/// Matrix from the space of a layer to that of the drawing, parents included.
pub fn layer_matrix(c: &Ctx, l: &DrawingLayer) -> Mat4 {
	let mut m = own_matrix(c, l);
	let mut up = &l.parent;
	for _ in 0..64 {
		let Some(p) = (!up.is_empty()).then(|| c.drawing.layer(up)).flatten() else { break };
		m = own_matrix(c, p) * m;
		up = &p.parent;
	}
	m
}
fn own_matrix(c: &Ctx, l: &DrawingLayer) -> Mat4 {
	let mut m = Mat4::from_translation(l.location - Vec3::Z * l.depth + l.pivot)
		* Mat4::from_mat3(r3d_core::euler_mat(l.rotation, r3d_core::RotationMode::Xyz) * r3d_core::glam::Mat3::from_diagonal(l.scale))
		* Mat4::from_translation(-l.pivot);
	if c.doc.objects.get(l.follow).is_some() {
		m = follow_matrix(c, l) * m;
	}
	m
}
/// How the thing a layer follows has moved, in the space of the drawing.
pub fn follow_matrix(c: &Ctx, l: &DrawingLayer) -> Mat4 {
	let here = if c.object == Id::NONE { Mat4::IDENTITY } else { c.matrix(c.object) };
	let mut m = here.inverse() * c.matrix(l.follow);
	if !l.follow_bone.is_empty()
		&& let Some(pose) = crate::rig::bone_change(c, l.follow, &l.follow_bone)
	{
		m *= pose;
	}
	m
}

/// A layer ready to paint.
pub struct Sheet {
	pub layer: usize,
	pub m: Mat4,
	pub pieces: Vec<Piece>,
}

fn one(c: &Ctx, l: &DrawingLayer, s: &Stroke, i: u32) -> Vec<Piece> {
	if !s.visible || s.alpha <= 0.0 {
		return Vec::new();
	}
	let mut v = if s.kind.is_empty() { vec![Piece::new(s.clone(), i)] } else { shape::expand(c, l, s, i) };
	let palette = c.drawing.materials.get(s.material.max(0) as usize).and_then(|m| c.doc.materials.get(*m)).filter(|m| !m.drawing.is_empty());
	if let Some(m) = palette {
		v.iter_mut().for_each(|p| use_material(&mut p.s, m));
	}
	if !s.modifiers.is_empty() {
		for p in &mut v {
			p.s.modifiers.clear();
		}
		modify::run(c, &s.modifiers, l, &mut v);
	}
	v
}
/// Settings of a material's `drawing` map replace those of the stroke with the same name.
fn use_material(s: &mut Stroke, m: &Material) {
	for (k, v) in &m.drawing {
		if let Some(f) = s.child_mut(k) {
			let _ = f.assign(v);
		}
	}
}
/// Pieces of one layer in its own space, layer modifiers applied.
pub fn pieces(c: &Ctx, l: &DrawingLayer) -> Vec<Piece> {
	pieces_from(c, l, &strokes_at(l, modify::time(c, l)))
}
pub fn pieces_from(c: &Ctx, l: &DrawingLayer, s: &[Stroke]) -> Vec<Piece> {
	let mut v: Vec<Piece> = if s.len() > 256 { s.par_iter().enumerate().flat_map_iter(|(i, s)| one(c, l, s, i as u32)).collect() } else { s.iter().enumerate().flat_map(|(i, s)| one(c, l, s, i as u32)).collect() };
	modify::run(c, &l.modifiers, l, &mut v);
	v
}
pub fn sheet(c: &Ctx, i: usize) -> Sheet {
	let l = &c.drawing.layers[i];
	if l.group { Sheet { layer: i, m: layer_matrix(c, l), pieces: Vec::new() } } else { sheet_from(c, i, &strokes_at(l, modify::time(c, l))) }
}
/// The same for other strokes than those of the present time.
pub fn sheet_from(c: &Ctx, i: usize, s: &[Stroke]) -> Sheet {
	let l = &c.drawing.layers[i];
	let mut v = pieces_from(c, l, s);
	if let Some(o) = c.doc.objects.get(c.object).filter(|o| !v.is_empty() || o.modifiers.iter().any(modify::makes)) {
		modify::run(c, &o.modifiers, l, &mut v);
	}
	Sheet { layer: i, m: layer_matrix(c, l), pieces: v }
}
/// Does a layer show, its groups and soloed neighbours considered?
pub fn shows(d: &Drawing, l: &DrawingLayer) -> bool {
	let solo = d.layers.iter().any(|l| l.solo);
	let mut seen_solo = !solo;
	let mut at = Some(l);
	for _ in 0..64 {
		let Some(x) = at else { break };
		if !x.visible {
			return false;
		}
		seen_solo |= x.solo;
		at = if x.parent.is_empty() { None } else { d.layer(&x.parent) };
	}
	seen_solo
}
/// All layers that show, bottom to top.
pub fn sheets(c: &Ctx) -> Vec<Sheet> {
	let list: Vec<usize> = (0..c.drawing.layers.len()).filter(|i| shows(c.drawing, &c.drawing.layers[*i])).collect();
	list.par_iter().map(|&i| sheet(c, i)).collect()
}
/// A piece as a plain stroke in the space of its layer: what exporters and "apply" want.
pub fn plain(mut p: Piece) -> Stroke {
	p.settle();
	p.s
}
