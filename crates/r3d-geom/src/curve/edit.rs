//! Commands for curves and text.
use super::{bezier, fix_handles, lines, text};
use crate::bvh::Points;
use crate::edit::deform::{Soft, falloff, weaker};
use crate::edit::{Ctx, context, some, v3};
use anyhow::{Result, bail};
use glam::Vec3;
use r3d_core::commands::add_object;
use r3d_core::{Curve, CurveHandle, CurvePoint, DataKind, Delta, Drag, FillMode, Font, Id, Lattice, Mode, NoParams, Object, ReflectEnum, Registry, Session, Spline, SplineKind, TextAlign, TextSettings};
use serde_json::{Value as Json, json};
use std::f32::consts::TAU;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CurveShape {
	#[default]
	Bezier,
	Circle,
	Nurbs,
	NurbsCircle,
	Path,
	Poly,
	Line,
	Arc,
	Rectangle,
	Polygon,
	Star,
	Spiral,
	Helix,
	/// through the points given in `points`
	Points,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pick {
	#[default]
	Toggle,
	Select,
	Deselect,
	Invert,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum How {
	#[default]
	Set,
	Add,
	Remove,
	Toggle,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kill {
	#[default]
	Points,
	Segments,
}

params! {
	struct AddCurve {
		/// bezier, circle, nurbs, nurbs_circle, path, poly, line, arc, rectangle, polygon, star, spiral, helix or points
		kind: CurveShape,
		/// Name of the object
		name: String,
		/// Size
		radius: f32 = 1.0,
		/// Inner radius of star and spiral, end radius of helix; default: half of the radius, for a helix the radius
		inner_radius: Option<f32>,
		/// Control points for `points`, in world space
		points: Vec<[f32; 3]>,
		/// Smooth Bezier curve that stays within this distance of `points`, as for a line drawn by hand; 0 = through control points
		fit: f32,
		/// Thickness at each of `points`
		radii: Vec<f32>,
		/// Join the last of `points` to the first
		cyclic: bool,
		/// Kind of spline for `points`: bezier, poly, nurbs or catmull_rom
		spline: SplineKind,
		/// Corners of polygon and star
		sides: u32 = 5,
		/// Rounds of spiral and helix
		turns: f32 = 3.0,
		/// Height of a helix
		height: f32 = 2.0,
		/// Degrees an arc covers
		angle: f32 = 180.0,
		/// Width and height of a rectangle; default: twice the radius
		size: Option<[f32; 2]>,
		/// Rounding of the corners of a rectangle
		corner_radius: f32,
		/// Lies in its plane, and closed outlines are filled
		flat: Option<bool>,
		/// Thickness to both sides
		extrude: f32,
		/// Radius of the round profile
		bevel_depth: f32,
		/// Steps from one control point to the next
		resolution: i32 = 12,
		/// Default: the 3D cursor
		location: Option<[f32; 3]>,
		/// Euler angles in degrees
		rotation: [f32; 3],
	}
	struct AddText {
		/// The text; \n starts a new line
		text: String = "Text".into(),
		/// Name of the object
		name: String,
		/// Font datablock or path of a font file; empty = the built-in font
		font: String,
		/// Height of the letters
		size: f32 = 1.0,
		/// left, center, right or justify
		align: TextAlign,
		/// Thickness to both sides
		extrude: f32,
		/// Rounding of the edges
		bevel_depth: f32,
		/// Make the letters bolder or thinner
		offset: f32,
		/// Wrap lines at this width, 0 = no wrapping
		box_width: f32,
		/// Default: the 3D cursor
		location: Option<[f32; 3]>,
		/// Euler angles in degrees; [90, 0, 0] makes it stand up
		rotation: [f32; 3],
	}
	struct SetText {
		/// Text objects; empty = the active object
		objects: Vec<String>,
		/// The text; \n starts a new line
		text: Option<String>,
		/// Font datablock or path of a font file; "" = the built-in font
		font: Option<String>,
		/// Height of the letters
		size: Option<f32>,
		/// left, center, right or justify
		align: Option<TextAlign>,
		/// Slant
		shear: Option<f32>,
		/// Space between letters, 1 = as the font wants
		char_spacing: Option<f32>,
		/// Space between words
		word_spacing: Option<f32>,
		/// Space between lines
		line_spacing: Option<f32>,
		/// Wrap lines at this width, 0 = no wrapping
		box_width: Option<f32>,
		/// Thickness to both sides
		extrude: Option<f32>,
		/// Rounding of the edges
		bevel_depth: Option<f32>,
	}
	struct FontFile {
		/// A .ttf or .otf file
		path: String,
	}
	struct SelectAll {
		/// select, deselect, invert, or toggle: nothing when something was selected
		action: Pick = Pick::Select,
	}
	struct Select {
		/// Points as [spline, point]
		points: Vec<[usize; 2]>,
		/// set, add, remove or toggle
		action: How,
	}
	struct LatticeSelect {
		/// Points as [u, v, w] numbers
		points: Vec<[usize; 3]>,
		/// set, add, remove or toggle
		action: How,
	}
	struct Linked {
		/// Pick the spline of this point, [spline, point]; default: splines with a selected point
		point: Option<[usize; 2]>,
		/// Take away instead
		deselect: bool,
	}
	struct Random {
		/// Share of the points
		ratio: f32 = 0.5,
		/// Random seed
		seed: u64,
	}
	struct Every {
		/// Leave out this many ...
		skip: usize = 1,
		/// ... after this many
		nth: usize = 1,
		/// Begin this much later
		offset: usize,
	}
	struct End {
		/// Take away instead
		deselect: bool,
	}
	struct Transform {
		#[serde(flatten)]
		delta: Delta,
		/// median, bounds, cursor, individual or active; default: the pivot setting
		pivot: Option<String>,
		/// left or right: only this handle of the selected points
		handle: String,
		#[serde(flatten)]
		soft: Soft,
	}
	struct SetPoint {
		/// The point as [spline, point]
		point: [usize; 2],
		/// New place in world space; its handles go along
		co: Option<[f32; 3]>,
		/// New place of the left handle in world space
		left: Option<[f32; 3]>,
		/// New place of the right handle in world space
		right: Option<[f32; 3]>,
	}
	struct Move {
		/// Move the new points by this much, in world space
		translate: [f32; 3],
	}
	struct AddPoint {
		/// Place in world space
		location: [f32; 3],
		/// Start a new spline even when an end is selected
		new_spline: bool,
	}
	struct Cuts {
		/// New points per segment
		number_cuts: u32 = 1,
	}
	struct Delete {
		/// points or segments (between selected points)
		kind: Kill,
	}
	struct Handles {
		/// free, aligned, vector or auto
		kind: CurveHandle,
		/// Only one side: left or right
		side: String,
	}
	struct Kind {
		/// poly, bezier, nurbs or catmull_rom
		kind: SplineKind,
	}
	struct Flag {
		/// Default: the other way round
		value: Option<bool>,
	}
	struct Tilt {
		/// Degrees to turn by
		angle: f32,
		/// Set this many degrees instead
		value: Option<f32>,
	}
	struct Radius {
		/// Multiply by
		factor: f32 = 1.0,
		/// Set this radius instead
		value: Option<f32>,
	}
	struct Weight {
		/// Pull of the points of a NURBS spline
		value: f32 = 1.0,
	}
	struct Smooth {
		/// How far towards the neighbours
		factor: f32 = 0.5,
		/// Number of rounds
		repeat: u32 = 1,
		/// Smooth the places
		position: bool = true,
		/// Smooth the tilt
		tilt: bool,
		/// Smooth the radius
		radius: bool,
		/// Smooth the weights
		weight: bool,
	}
	struct Decimate {
		/// Share of the points to keep
		ratio: f32 = 0.5,
	}
	struct Material {
		/// Material slot
		slot: i32,
	}
	struct Which {
		/// Curve objects; empty = the active object
		objects: Vec<String>,
	}
}

/// Handles that go straight along the line through the given control points.
fn spline(kind: SplineKind, p: &[Vec3], cyclic: bool, res: i32) -> Spline {
	let h = if kind == SplineKind::Poly { CurveHandle::Vector } else { CurveHandle::Auto };
	let mut s = Spline { kind, cyclic, endpoint: !cyclic, resolution: res.max(1), points: p.iter().map(|&co| CurvePoint { co, left: co, right: co, left_type: h, right_type: h, ..Default::default() }).collect(), ..Default::default() };
	fix_handles(&mut s);
	s
}
fn vector(mut s: Spline) -> Spline {
	s.points.iter_mut().for_each(|p| (p.left_type, p.right_type) = (CurveHandle::Vector, CurveHandle::Vector));
	fix_handles(&mut s);
	s
}
/// Arc of a circle as Bezier pieces of at most a quarter: 4/3 tan(a / 4) is the length of their handles.
pub fn arc(c: Vec3, r: f32, from: f32, by: f32) -> Vec<CurvePoint> {
	let n = (by.abs() / (TAU / 4.0) - 1e-4).ceil().max(1.0) as usize;
	let step = by / n as f32;
	let k = 4.0 / 3.0 * (step / 4.0).tan() * r;
	(0..=n)
		.map(|i| {
			let (s, q) = (from + step * i as f32).sin_cos();
			let (co, d) = (c + Vec3::new(q, s, 0.0) * r, Vec3::new(-s, q, 0.0) * k);
			CurvePoint { co, left: co - d, right: co + d, left_type: CurveHandle::Aligned, right_type: CurveHandle::Aligned, ..Default::default() }
		})
		.collect()
}
fn ring(r: f32) -> Spline {
	let mut p = arc(Vec3::ZERO, r, 0.0, TAU);
	let l = p.pop().unwrap();
	p[0].left = l.left;
	p.iter_mut().for_each(|p| (p.left_type, p.right_type) = (CurveHandle::Auto, CurveHandle::Auto));
	Spline { points: p, cyclic: true, ..Default::default() }
}
fn shape(a: &AddCurve) -> Result<(Vec<Spline>, bool, &'static str)> {
	let r = a.radius;
	let res = a.resolution;
	let v = |x: f32, y: f32| Vec3::new(x, y, 0.0) * r;
	let n = a.sides.max(2) as usize;
	let on = |r: f32, t: f32| Vec3::new(r * t.cos(), r * t.sin(), 0.0);
	let (mut s, flat, name) = match a.kind {
		CurveShape::Bezier => {
			let mut s = spline(SplineKind::Bezier, &[v(-1.0, 0.0), v(1.0, 0.0)], false, res);
			for (p, h) in s.points.iter_mut().zip([v(0.5, 0.5), v(1.0, 0.0)]) {
				(p.left, p.right) = (p.co - h, p.co + h);
				(p.left_type, p.right_type) = (CurveHandle::Aligned, CurveHandle::Aligned);
			}
			(s, false, "Bezier")
		}
		CurveShape::Circle => (ring(r), false, "Circle"),
		CurveShape::Nurbs => (spline(SplineKind::Nurbs, &[v(-1.5, 0.0), v(-1.0, 1.0), v(1.0, 1.0), v(1.5, 0.0)], false, res), false, "Nurbs"),
		CurveShape::NurbsCircle => {
			// a cubic with twelve points strays from a circle by less than a thousandth
			let k = r * 3.0 / (2.0 + (TAU / 12.0).cos());
			(spline(SplineKind::Nurbs, &(0..12).map(|i| on(k, TAU * i as f32 / 12.0)).collect::<Vec<_>>(), true, res), false, "Nurbs Circle")
		}
		CurveShape::Path => (spline(SplineKind::Nurbs, &[v(-2.0, 0.0), v(-1.0, 0.0), v(0.0, 0.0), v(1.0, 0.0), v(2.0, 0.0)], false, res), false, "Path"),
		CurveShape::Poly => (spline(SplineKind::Poly, &[v(-1.0, 0.0), v(-0.5, 1.0), v(0.5, -1.0), v(1.0, 0.0)], false, res), false, "Polyline"),
		CurveShape::Line => (spline(SplineKind::Poly, &[v(-1.0, 0.0), v(1.0, 0.0)], false, res), false, "Line"),
		CurveShape::Arc => (Spline { points: arc(Vec3::ZERO, r, 0.0, a.angle.clamp(-360.0, 360.0).to_radians()), ..Default::default() }, false, "Arc"),
		CurveShape::Rectangle => {
			let h = a.size.map_or(glam::Vec2::splat(r), |s| glam::Vec2::from(s) * 0.5).abs();
			let k = a.corner_radius.clamp(0.0, h.min_element());
			if k > 0.0 {
				let mut p = Vec::new();
				for (i, (x, y)) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].into_iter().enumerate() {
					p.extend(arc(Vec3::new(x * (h.x - k), y * (h.y - k), 0.0), k, TAU / 4.0 * i as f32, TAU / 4.0));
				}
				let mut s = Spline { points: p, cyclic: true, ..Default::default() };
				for (i, p) in s.points.iter_mut().enumerate() {
					*(if i % 2 == 0 { &mut p.left_type } else { &mut p.right_type }) = CurveHandle::Vector;
					*(if i % 2 == 0 { &mut p.right_type } else { &mut p.left_type }) = CurveHandle::Free;
				}
				(s, true, "Rectangle")
			} else {
				(vector(spline(SplineKind::Bezier, &[Vec3::new(-h.x, -h.y, 0.0), Vec3::new(h.x, -h.y, 0.0), Vec3::new(h.x, h.y, 0.0), Vec3::new(-h.x, h.y, 0.0)], true, res)), true, "Rectangle")
			}
		}
		CurveShape::Polygon => (vector(spline(SplineKind::Bezier, &(0..n.max(3)).map(|i| on(r, TAU * (i as f32 / n.max(3) as f32 + 0.25))).collect::<Vec<_>>(), true, res)), true, "Polygon"),
		CurveShape::Star => (vector(spline(SplineKind::Bezier, &(0..2 * n).map(|i| on(if i % 2 == 0 { r } else { a.inner_radius.unwrap_or(r * 0.5) }, TAU * (i as f32 / (2 * n) as f32 + 0.25))).collect::<Vec<_>>(), true, res)), true, "Star"),
		CurveShape::Spiral | CurveShape::Helix => {
			let helix = a.kind == CurveShape::Helix;
			let k = (a.turns.abs() * 8.0).ceil().clamp(2.0, 1e5) as usize;
			let end = if helix { a.inner_radius.unwrap_or(r) } else { r };
			let start = if helix { r } else { a.inner_radius.unwrap_or(0.0) };
			let p: Vec<Vec3> = (0..=k)
				.map(|i| {
					let t = i as f32 / k as f32;
					on(start + (end - start) * t, TAU * a.turns * t) + if helix { Vec3::Z * a.height * t } else { Vec3::ZERO }
				})
				.collect();
			(spline(SplineKind::Bezier, &p, false, res), false, if helix { "Helix" } else { "Spiral" })
		}
		CurveShape::Points => {
			if a.points.len() < 2 {
				bail!("`points` needs at least two points");
			}
			let p: Vec<Vec3> = a.points.iter().map(|&p| v3(p)).collect();
			if a.fit > 0.0 {
				let points = super::fit::fit(&p, &a.radii, a.fit);
				(Spline { kind: SplineKind::Bezier, cyclic: a.cyclic && points.len() > 2, points, ..Default::default() }, false, "Curve")
			} else {
				let mut s = spline(a.spline, &p, a.cyclic, res);
				s.points.iter_mut().zip(&a.radii).for_each(|(p, r)| p.radius = *r);
				(s, false, "Curve")
			}
		}
	};
	s.resolution = res.max(1);
	s.points.iter_mut().for_each(|p| p.selected = true);
	Ok((vec![s], flat, name))
}

fn place(s: &Session, o: &mut Object, location: Option<[f32; 3]>, rotation: [f32; 3]) {
	o.location = location.map_or(s.doc.active_scene().cursor.location, v3);
	o.rotation_euler = v3(rotation).map(f32::to_radians);
}

fn add_curve(s: &mut Session, a: AddCurve) -> Result<Json> {
	let (mut l, flat, name) = shape(&a)?;
	if s.mode == Mode::Edit
		&& let Ok((o, id)) = active(s)
	{
		// into the curve being edited
		let w = r3d_core::invertible(s.doc.world_matrix(o)).inverse();
		{
			let mut t = Object::default();
			if a.kind != CurveShape::Points {
				place(s, &mut t, a.location, a.rotation);
			}
			let m = w * t.basis();
			l.iter_mut().flat_map(|s| &mut s.points).for_each(|p| (p.co, p.left, p.right) = (m.transform_point3(p.co), m.transform_point3(p.left), m.transform_point3(p.right)));
		}
		let c = s.doc.curves.get_mut(id).unwrap();
		c.splines.iter_mut().flat_map(|s| &mut s.points).for_each(|p| p.selected = false);
		c.splines.extend(l);
		return Ok(json!({ "name": s.doc.objects.get(o).unwrap().name, "splines": s.doc.curves.get(id).unwrap().splines.len() }));
	}
	let name = if a.name.is_empty() { name } else { &a.name };
	let flat = a.flat.unwrap_or(flat);
	let c = Curve { name: name.into(), flat, splines: l, fill: if flat { FillMode::Both } else { FillMode::Full }, extrude: a.extrude, bevel_depth: a.bevel_depth, ..Default::default() };
	let id = s.doc.add(c);
	let mut o = Object::new(name, Some(id.into()));
	if a.kind == CurveShape::Points {
		o.rotation_euler = v3(a.rotation).map(f32::to_radians);
		o.location = a.location.map_or(Vec3::ZERO, v3);
	} else {
		place(s, &mut o, a.location, a.rotation);
	}
	add_object(s, o)
}

/// A font by the name of its datablock or its file.
fn font(s: &mut Session, name: &str) -> Result<Id<Font>> {
	if name.is_empty() {
		return Ok(Id::NONE);
	}
	if let Some(r) = s.doc.lookup(DataKind::Font, name) {
		return Ok(r.id().unwrap());
	}
	let path = s.abs_path(name);
	let data = std::fs::read(&path).map_err(|e| anyhow::anyhow!("no font '{name}' in the file and none at {}: {e}", path.display()))?;
	let title = text::name(&data).ok_or_else(|| anyhow::anyhow!("{} is not a TrueType or OpenType font", path.display()))?;
	if let Some((id, _)) = s.doc.fonts.iter().find(|f| f.1.data.len() == data.len() && f.1.data[..] == data[..]) {
		return Ok(id);
	}
	Ok(s.doc.add(Font { name: title, path: name.into(), data: data.into(), ..Default::default() }))
}
fn add_text(s: &mut Session, a: AddText) -> Result<Json> {
	let f = font(s, &a.font)?;
	let name = if a.name.is_empty() { "Text" } else { &a.name };
	let t = TextSettings { enabled: true, body: a.text.clone(), font: f, size: a.size, align: a.align, box_width: a.box_width, ..Default::default() };
	let c = Curve { name: name.into(), flat: true, fill: FillMode::Both, extrude: a.extrude, bevel_depth: a.bevel_depth, offset: a.offset, text: t, ..Default::default() };
	let id = s.doc.add(c);
	let mut o = Object::new(name, Some(id.into()));
	place(s, &mut o, a.location, a.rotation);
	add_object(s, o)
}
fn set_text(s: &mut Session, a: SetText) -> Result<Json> {
	let f = a.font.as_deref().map(|f| font(s, f)).transpose()?;
	let l = if a.objects.is_empty() { vec![s.active()?] } else { s.targets(&a.objects)? };
	let mut names = Vec::new();
	for o in l {
		let o = s.doc.objects.get(o).unwrap();
		let Some(c) = o.data_id::<Curve>().and_then(|id| s.doc.curves.get_mut(id)).filter(|c| c.text.enabled) else {
			bail!("{} is not a text object; add one with object.add_text", o.name);
		};
		names.push(o.name.clone());
		let t = &mut c.text;
		macro_rules! set {
			($($f:ident => $to:expr),*) => { $(if let Some(v) = a.$f.clone() { $to = v; })* };
		}
		set!(text => t.body, size => t.size, align => t.align, shear => t.shear, char_spacing => t.char_spacing, word_spacing => t.word_spacing, line_spacing => t.line_spacing, box_width => t.box_width, extrude => c.extrude, bevel_depth => c.bevel_depth);
		if let Some(f) = f {
			t.font = f;
		}
	}
	Ok(json!({ "objects": names }))
}

pub fn active(s: &Session) -> Result<(Id<Object>, Id<Curve>)> {
	let o = s.active()?;
	let ob = s.doc.objects.get(o).unwrap();
	match ob.data_id::<Curve>() {
		Some(id) => Ok((o, id)),
		None => bail!("{} is not a curve", ob.name),
	}
}
pub fn in_edit_mode(s: &Session) -> Result<(), String> {
	if s.mode != Mode::Edit {
		return Err("only in edit mode; run mode.set {\"mode\": \"edit\"} with a curve as the active object".into());
	}
	let id = active(s).map_err(|e| e.to_string())?.1;
	if s.doc.curves.get(id).is_some_and(|c| c.text.enabled) {
		return Err("this is a text object; change it with text3d.set or make it a curve with object.convert".into());
	}
	Ok(())
}

/// Points of the active lattice as a spline, so that they can be picked and moved like those of a curve.
fn lattice(s: &mut Session, f: impl FnOnce(&mut Curve, &Ctx, [usize; 3]) -> Result<Json>) -> Result<Json> {
	let (o, id) = active_lattice(s)?;
	let x = context(s, o);
	let l = s.doc.lattices.get(id).unwrap();
	let d = l.dims();
	let n = d[0] * d[1] * d[2];
	let co = |i: usize| if l.points.len() == n { l.points[i] } else { l.rest_point(i % d[0], i / d[0] % d[1], i / d[0] / d[1]) };
	let points = (0..n).map(|i| CurvePoint { co: co(i), selected: l.selected.get(i).is_some_and(|x| *x != 0), ..Default::default() }).collect();
	let mut c = Curve { splines: vec![Spline { points, ..Default::default() }], ..Default::default() };
	let mut j = f(&mut c, &x, d)?;
	let p = &c.splines[0].points;
	let l = s.doc.lattices.get_mut(id).unwrap();
	if (0..n).any(|i| p[i].co != l.points.get(i).copied().unwrap_or(l.rest_point(i % d[0], i / d[0] % d[1], i / d[0] / d[1]))) {
		l.points = p.iter().map(|p| p.co).collect::<Vec<_>>().into();
	}
	l.selected = p.iter().map(|p| p.selected as u8).collect::<Vec<_>>().into();
	if j.is_null() {
		j = json!({ "selected": p.iter().filter(|p| p.selected).count() });
	}
	Ok(j)
}
fn active_lattice(s: &Session) -> Result<(Id<Object>, Id<Lattice>)> {
	let o = s.active()?;
	let ob = s.doc.objects.get(o).unwrap();
	ob.data_id::<Lattice>().map(|l| (o, l)).ok_or_else(|| anyhow::anyhow!("{} is not a lattice", ob.name))
}
fn in_lattice(s: &Session) -> Result<(), String> {
	if s.mode != Mode::Edit {
		return Err("only in edit mode; run mode.set {\"mode\": \"edit\"} with a lattice as the active object".into());
	}
	active_lattice(s).map(|_| ()).map_err(|e| e.to_string())
}

/// Change the active curve; handles are put right afterwards.
fn edit(s: &mut Session, f: impl FnOnce(&mut Curve, &Ctx) -> Result<Json>) -> Result<Json> {
	let (o, id) = active(s)?;
	let x = context(s, o);
	let mut c = s.doc.curves.get(id).unwrap().clone();
	let extra = f(&mut c, &x)?;
	c.splines.retain(|s| !s.points.is_empty());
	for s in &mut c.splines {
		s.cyclic &= s.points.len() > 1;
		if c.flat {
			s.points.iter_mut().for_each(|p| (p.co.z, p.left.z, p.right.z) = (0.0, 0.0, 0.0));
		}
		fix_handles(s);
	}
	let all = || c.splines.iter().flat_map(|s| &s.points);
	let mut j = json!({ "splines": c.splines.len(), "points": all().count(), "selected": all().filter(|p| p.selected).count() });
	if let Json::Object(e) = extra {
		j.as_object_mut().unwrap().extend(e);
	}
	*s.doc.curves.get_mut(id).unwrap() = c;
	Ok(j)
}
fn done() -> Result<Json> {
	Ok(Json::Null)
}
fn picked(c: &Curve) -> Result<Vec<(usize, usize)>> {
	let l: Vec<_> = c.splines.iter().enumerate().flat_map(|(i, s)| s.points.iter().enumerate().filter(|p| p.1.selected).map(move |p| (i, p.0))).collect();
	some(&l, "curve point")?;
	Ok(l)
}
fn unpick(c: &mut Curve) {
	c.splines.iter_mut().flat_map(|s| &mut s.points).for_each(|p| p.selected = false);
}
fn check(c: &Curve, p: [usize; 2]) -> Result<()> {
	if c.splines.get(p[0]).is_none_or(|s| p[1] >= s.points.len()) {
		bail!("there is no point {} on spline {}; the curve has {} splines", p[1], p[0], c.splines.len());
	}
	Ok(())
}
/// Runs of neighbouring points for which `on` holds: indices in order. A run may pass the start of a closed spline.
fn runs(s: &Spline, on: impl Fn(&CurvePoint) -> bool) -> Vec<Vec<usize>> {
	let n = s.points.len();
	let start = if s.cyclic { s.points.iter().position(|p| !on(p)).unwrap_or(0) } else { 0 };
	let mut out: Vec<Vec<usize>> = vec![Vec::new()];
	for k in 0..n {
		let i = (start + k) % n;
		if on(&s.points[i]) {
			out.last_mut().unwrap().push(i);
		} else {
			out.push(Vec::new());
		}
	}
	out.retain(|r| !r.is_empty());
	out
}
fn flip(s: &mut Spline) {
	s.points.reverse();
	for p in &mut s.points {
		std::mem::swap(&mut p.left, &mut p.right);
		std::mem::swap(&mut p.left_type, &mut p.right_type);
		p.tilt = -p.tilt;
	}
}
/// Splines made of runs of an existing one.
fn pieces(s: &Spline, on: impl Fn(&CurvePoint) -> bool + Copy) -> Vec<Spline> {
	runs(s, on).into_iter().map(|r| Spline { cyclic: s.cyclic && r.len() == s.points.len(), points: r.iter().map(|&i| s.points[i].clone()).collect(), ..s.clone() }).collect()
}

fn transform(c: &mut Curve, x: &Ctx, a: &Transform) -> Result<Json> {
	let sel = picked(c)?;
	let world = |p: Vec3| x.world.transform_point3(p);
	let at = |c: &Curve, i: (usize, usize)| world(c.splines[i.0].points[i.1].co);
	let name = a.pivot.as_deref().unwrap_or(&x.tools.pivot);
	let mean = |l: &[(usize, usize)]| crate::edit::deform::mean(l.iter().map(|&i| at(c, i)));
	let mid = match name {
		"cursor" => world(x.cursor),
		"active" => at(c, *sel.last().unwrap()),
		"bounds" => {
			let (lo, hi) = sel.iter().fold((Vec3::MAX, Vec3::MIN), |(l, h), &i| (l.min(at(c, i)), h.max(at(c, i))));
			(lo + hi) * 0.5
		}
		_ => mean(&sel),
	};
	// share of the movement and pivot of every point
	let mut todo: Vec<((usize, usize), f32, Vec3)> = Vec::new();
	let own = name == "individual" && a.delta.center.is_none();
	let mut centers = rustc_hash::FxHashMap::default();
	for (i, s) in c.splines.iter().enumerate() {
		for r in runs(s, |p| p.selected) {
			let l: Vec<_> = r.iter().map(|&p| (i, p)).collect();
			let m = if own { mean(&l) } else { mid };
			l.iter().for_each(|k| {
				centers.insert(*k, m);
				todo.push((*k, 1.0, m));
			});
		}
	}
	let t = &x.tools;
	let size = a.soft.size.unwrap_or(t.proportional_size);
	if a.soft.proportional.unwrap_or(t.proportional) && size > 0.0 {
		let kind = a.soft.falloff.as_deref().unwrap_or(&t.proportional_falloff);
		let connected = a.soft.connected.unwrap_or(t.proportional_connected);
		let p: Vec<Vec3> = sel.iter().map(|&i| at(c, i)).collect();
		let near = Points::new(&p);
		for (i, s) in c.splines.iter().enumerate() {
			let n = s.points.len();
			let q: Vec<Vec3> = s.points.iter().map(|p| world(p.co)).collect();
			let mut best: Vec<(f32, usize)> = s.points.iter().enumerate().map(|(j, p)| (if p.selected { 0.0 } else { f32::MAX }, j)).collect();
			if connected {
				for back in [false, true] {
					for k in 0..2 * n {
						let j = if back { 2 * n - 1 - k } else { k } % n;
						let o = if back { (j + 1) % n } else { (j + n - 1) % n };
						if !s.cyclic && o.abs_diff(j) != 1 {
							continue;
						}
						let d = best[o].0 + q[j].distance(q[o]);
						if d < best[j].0 {
							best[j] = (d, best[o].1);
						}
					}
				}
			}
			for (j, p) in s.points.iter().enumerate().filter(|p| !p.1.selected && !p.1.hidden) {
				let (d, m) = if connected { (best[j].0, centers.get(&(i, best[j].1)).copied()) } else { near.nearest(q[j], size).map_or((f32::MAX, None), |(k, d)| (d, centers.get(&sel[k as usize]).copied())) };
				if d <= size && !p.hidden {
					todo.push(((i, j), falloff(kind, 1.0 - d / size, crate::testing::Rng((i * 7919 + j) as u64).f()), m.unwrap_or(mid)));
				}
			}
		}
	}
	let inv = x.world.inverse();
	if !a.handle.is_empty() {
		let right = match a.handle.as_str() { "left" => false, "right" => true, o => bail!("unknown handle '{o}'; use left or right") };
		for (i, _, m) in todo.iter().filter(|x| x.1 == 1.0) {
			let mat = inv * weaker(&a.delta, 1.0, *m) * x.world;
			let p = &mut c.splines[i.0].points[i.1];
			let q = mat.transform_point3(if right { p.right } else { p.left });
			move_handle(p, right, q);
		}
		return Ok(json!({ "moved": sel.len() }));
	}
	let turns = a.delta.rotate.is_some() || a.delta.scale.is_some() || a.delta.axis.is_some();
	let whole: Vec<bool> = c.splines.iter().map(|s| s.points.iter().all(|p| p.selected)).collect();
	for (i, w, m) in &todo {
		let mat = inv * weaker(&a.delta, *w, *m) * x.world;
		let p = &mut c.splines[i.0].points[i.1];
		if turns && !whole[i.0] {
			// automatic handles would not turn along
			for h in [&mut p.left_type, &mut p.right_type] {
				if *h == CurveHandle::Auto {
					*h = CurveHandle::Aligned;
				}
			}
		}
		(p.co, p.left, p.right) = (mat.transform_point3(p.co), mat.transform_point3(p.left), mat.transform_point3(p.right));
	}
	Ok(json!({ "moved": todo.len() }))
}

/// A handle that is moved by hand is no longer automatic; an aligned one turns the other with it.
fn move_handle(p: &mut CurvePoint, right: bool, q: Vec3) {
	for h in [&mut p.left_type, &mut p.right_type] {
		*h = match *h { CurveHandle::Auto => CurveHandle::Aligned, CurveHandle::Vector => CurveHandle::Free, h => h };
	}
	let (own, other, kind) = if right { (&mut p.right, &mut p.left, p.left_type) } else { (&mut p.left, &mut p.right, p.right_type) };
	*own = q;
	if kind == CurveHandle::Aligned {
		*other = p.co - (q - p.co).normalize_or_zero() * other.distance(p.co);
	}
}
fn shift(p: &mut CurvePoint, d: Vec3) {
	p.co += d;
	p.left += d;
	p.right += d;
}
fn extrude(c: &mut Curve, x: &Ctx, a: &Move) -> Result<Json> {
	picked(c)?;
	let d = x.vec(v3(a.translate));
	let mut fresh = Vec::new();
	let mut made = 0;
	for s in &mut c.splines {
		let n = s.points.len();
		let r = runs(s, |p| p.selected);
		let moved = |i: usize| {
			let mut p = s.points[i].clone();
			shift(&mut p, d);
			p
		};
		let end = |i: usize| (!s.cyclic && s.points[i].selected).then(|| moved(i));
		let tail = end(n - 1);
		// a spline that is selected as a whole only goes on at its end
		let head = end(0).filter(|_| n > 1 && r[0].len() < n);
		for r in r.iter().filter(|r| s.cyclic || !(r.contains(&0) || r.contains(&(n - 1)))) {
			let mut p: Vec<CurvePoint> = r.iter().map(|&i| moved(i)).collect();
			made += p.len();
			if p.len() == 1 {
				// a branch
				p.insert(0, CurvePoint { selected: false, ..s.points[r[0]].clone() });
			}
			fresh.push(Spline { points: p, cyclic: s.cyclic && r.len() == n, ..s.clone() });
		}
		s.points.iter_mut().for_each(|p| p.selected = false);
		made += head.is_some() as usize + tail.is_some() as usize;
		s.points.extend(tail);
		s.points.splice(0..0, head);
	}
	c.splines.extend(fresh);
	Ok(json!({ "new": made }))
}

fn add_point(c: &mut Curve, x: &Ctx, a: &AddPoint) -> Result<Json> {
	let p = x.world.inverse().transform_point3(v3(a.location));
	let ends: Vec<(usize, bool)> = c.splines.iter().enumerate().filter(|s| !s.1.cyclic).flat_map(|(i, s)| [(i, false, s.points.first()), (i, true, s.points.last())]).filter(|e| e.2.is_some_and(|p| p.selected)).map(|e| (e.0, e.1)).collect();
	unpick(c);
	let new = CurvePoint { co: p, left: p, right: p, selected: true, ..Default::default() };
	let end = ends.iter().find(|e| e.1).or(ends.first()).filter(|_| !a.new_spline);
	let at = match end {
		Some(&(i, last)) => {
			let s = &mut c.splines[i];
			let old = if last { s.points.last() } else { s.points.first() }.unwrap();
			let new = CurvePoint { tilt: old.tilt, radius: old.radius, left_type: old.left_type, right_type: old.right_type, ..new };
			let k = if last { s.points.len() } else { 0 };
			s.points.insert(k, new);
			[i, k]
		}
		None => {
			let kind = c.splines.last().map_or(SplineKind::Bezier, |s| s.kind);
			let res = c.splines.last().map_or(12, |s| s.resolution);
			c.splines.push(Spline { kind, resolution: res, points: vec![new], ..Default::default() });
			[c.splines.len() - 1, 0]
		}
	};
	Ok(json!({ "point": at }))
}

/// Cut a Bezier piece: handles of the first half, the new point with its handles, handle of the second half (de Casteljau).
fn halve(a: Vec3, b: Vec3, c: Vec3, d: Vec3, t: f32) -> [Vec3; 5] {
	let (ab, bc, cd) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
	let (l, r) = (ab.lerp(bc, t), bc.lerp(cd, t));
	[ab, l, l.lerp(r, t), r, cd]
}
/// New points on the pieces for which `on` holds, without changing the shape of Bezier and straight pieces.
pub fn subdivide(s: &mut Spline, cuts: usize, on: impl Fn(usize) -> bool) -> usize {
	let n = s.points.len();
	let segs = if n < 2 { 0 } else if s.cyclic { n } else { n - 1 };
	let old = s.points.clone();
	let mut out: Vec<CurvePoint> = Vec::with_capacity(n * (cuts + 1));
	let mut wrap = None;
	for i in 0..n {
		let mut p = old[i].clone();
		if let Some((l, t)) = out.pop().map(|p: CurvePoint| (p.left, p.left_type)).filter(|_| i > 0 && on(i - 1) && i <= segs) {
			// left behind by the piece before
			(p.left, p.left_type) = (l, t);
		}
		if i >= segs || !on(i) || cuts == 0 {
			out.push(p);
			if i + 1 < n {
				out.push(old[i + 1].clone());
			}
			continue;
		}
		let e = &old[(i + 1) % n];
		let straight = s.kind != SplineKind::Bezier || (p.right_type == CurveHandle::Vector && e.left_type == CurveHandle::Vector);
		let mut end = e.clone();
		if !straight {
			if p.right_type == CurveHandle::Auto || p.right_type == CurveHandle::Vector {
				(p.left_type, p.right_type) = (if p.left_type == CurveHandle::Auto { CurveHandle::Aligned } else { p.left_type }, if p.right_type == CurveHandle::Auto { CurveHandle::Aligned } else { CurveHandle::Free });
			}
			if end.left_type == CurveHandle::Auto || end.left_type == CurveHandle::Vector {
				(end.left_type, end.right_type) = (if end.left_type == CurveHandle::Auto { CurveHandle::Aligned } else { CurveHandle::Free }, if end.right_type == CurveHandle::Auto { CurveHandle::Aligned } else { end.right_type });
			}
		}
		let (mut a, mut b, mut c) = (p.co, p.right, end.left);
		let mix = |t: f32| CurvePoint { tilt: old[i].tilt + (e.tilt - old[i].tilt) * t, radius: old[i].radius + (e.radius - old[i].radius) * t, weight: old[i].weight + (e.weight - old[i].weight) * t, selected: old[i].selected && e.selected, ..old[i].clone() };
		out.push(p);
		for j in 0..cuts {
			let mut q = mix((j + 1) as f32 / (cuts + 1) as f32);
			if straight {
				q.co = old[i].co.lerp(e.co, (j + 1) as f32 / (cuts + 1) as f32);
				if s.kind == SplineKind::CatmullRom {
					q.co = super::line(&Spline { points: old.clone(), resolution: (cuts + 1) as i32, ..s.clone() }, None).p[i * (cuts + 1) + j + 1];
				}
				(q.left, q.right) = (q.co, q.co);
			} else {
				let h = halve(a, b, c, end.co, 1.0 / (cuts + 1 - j) as f32);
				out.last_mut().unwrap().right = h[0];
				(q.left, q.co, q.right) = (h[1], h[2], h[3]);
				(q.left_type, q.right_type) = (CurveHandle::Aligned, CurveHandle::Aligned);
				(a, b, c) = (h[2], h[3], h[4]);
			}
			out.push(q);
		}
		end.left = c;
		if i + 1 < n {
			out.push(end);
		} else {
			wrap = Some((end.left, end.left_type, end.right_type));
		}
	}
	if let Some((l, t, r)) = wrap {
		(out[0].left, out[0].left_type) = (l, t);
		if out[0].right_type == CurveHandle::Auto {
			out[0].right_type = r;
		}
	}
	let made = out.len() - n;
	s.points = out;
	made
}

/// Take a point out of a Bezier spline and lengthen the handles beside it so that the shape hardly changes.
fn dissolve(s: &mut Spline, i: usize) {
	let n = s.points.len();
	let inner = s.cyclic || (i > 0 && i + 1 < n);
	if s.kind == SplineKind::Bezier && inner && n > 2 {
		let (a, b) = ((i + n - 1) % n, (i + 1) % n);
		let (pa, p, pb) = (s.points[a].clone(), s.points[i].clone(), s.points[b].clone());
		if !(pa.right_type == CurveHandle::Vector && p.left_type == CurveHandle::Vector) || !(p.right_type == CurveHandle::Vector && pb.left_type == CurveHandle::Vector) {
			let len = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| (0..8).map(|k| bezier(a, b, c, d, k as f32 / 8.0).distance(bezier(a, b, c, d, (k + 1) as f32 / 8.0))).sum::<f32>();
			let (la, lb) = (len(pa.co, pa.right, p.left, p.co), len(p.co, p.right, pb.left, pb.co));
			let t = (la / (la + lb).max(1e-20)).clamp(0.05, 0.95);
			let free = |h: &mut CurveHandle| if matches!(h, CurveHandle::Auto) { *h = CurveHandle::Aligned } else if *h == CurveHandle::Vector { *h = CurveHandle::Free };
			for k in [a, b] {
				let q = &mut s.points[k];
				free(&mut q.left_type);
				free(&mut q.right_type);
			}
			s.points[a].right = pa.co + (pa.right - pa.co) / t;
			s.points[b].left = pb.co + (pb.left - pb.co) / (1.0 - t);
		}
	}
	s.points.remove(i);
}
/// How far the shape moves when a point is dissolved.
fn cost(s: &Spline, i: usize) -> f32 {
	let n = s.points.len();
	if !s.cyclic && (i == 0 || i + 1 == n) || n <= 2 {
		return f32::MAX;
	}
	let at = |k: usize| s.points[(i + n + k - 2) % n].clone();
	let mut l = Spline { points: vec![at(1), at(2), at(3)], cyclic: false, ..s.clone() };
	if s.kind != SplineKind::Bezier {
		let d = l.points[2].co - l.points[0].co;
		let p = l.points[1].co - l.points[0].co;
		return p.distance(d * (p.dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0));
	}
	let (a, b) = (l.points[0].clone(), l.points[1].clone());
	let e = l.points[2].clone();
	dissolve(&mut l, 1);
	let (p, q) = (&l.points[0], &l.points[1]);
	let new: Vec<Vec3> = (0..=32).map(|k| bezier(p.co, p.right, q.left, q.co, k as f32 / 32.0)).collect();
	let far = |p: Vec3| new.windows(2).map(|w| { let d = w[1] - w[0]; p.distance(w[0] + d * ((p - w[0]).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0)) }).fold(f32::MAX, f32::min);
	[(&a, &b, 0.5), (&b, &e, 0.0), (&b, &e, 0.5)].iter().map(|(a, b, t)| far(bezier(a.co, a.right, b.left, b.co, *t))).fold(0.0, f32::max)
}

fn delete(c: &mut Curve, a: &Delete) -> Result<Json> {
	picked(c)?;
	if a.kind == Kill::Points {
		c.splines.iter_mut().for_each(|s| s.points.retain(|p| !p.selected));
		return done();
	}
	let mut out = Vec::new();
	let mut gone = 0;
	for s in &c.splines {
		let n = s.points.len();
		let segs = if n < 2 { 0 } else if s.cyclic { n } else { n - 1 };
		let cut: Vec<bool> = (0..n).map(|i| i < segs && s.points[i].selected && s.points[(i + 1) % n].selected).collect();
		gone += cut.iter().filter(|x| **x).count();
		let Some(k) = cut.iter().position(|x| *x) else {
			out.push(s.clone());
			continue;
		};
		// begin behind a gap
		let start = if s.cyclic { k + 1 } else { 0 };
		let mut cur = Vec::new();
		for j in 0..n {
			let i = (start + j) % n;
			cur.push(s.points[i].clone());
			if cut[i] || j + 1 == n {
				let p = std::mem::take(&mut cur);
				if p.len() > 1 {
					out.push(Spline { points: p, cyclic: false, ..s.clone() });
				}
			}
		}
	}
	if gone == 0 {
		bail!("select two neighbouring points to delete the segment between them");
	}
	c.splines = out;
	Ok(json!({ "deleted_segments": gone }))
}

fn make_segment(c: &mut Curve) -> Result<Json> {
	let ends: Vec<(usize, bool)> = c.splines.iter().enumerate().filter(|s| !s.1.cyclic).flat_map(|(i, s)| {
		let n = s.points.len();
		[(n > 0 && s.points[0].selected, (i, false)), (n > 1 && s.points[n - 1].selected, (i, true))]
	}).filter(|e| e.0).map(|e| e.1).collect();
	let one = |i: usize| ends.iter().filter(|e| e.0 == i).count();
	// both ends of a single spline: close it
	if ends.len() == 2 && ends[0].0 == ends[1].0 {
		let s = &mut c.splines[ends[0].0];
		(s.cyclic, s.endpoint) = (true, false);
		return Ok(json!({ "closed": true }));
	}
	let Some(a) = ends.first().copied() else { bail!("select the ends of two splines, or both ends of one") };
	let Some(b) = ends.iter().copied().find(|e| e.0 != a.0 && (one(e.0) == 1 || e.1 != a.1 || c.splines[e.0].points.len() == 1)).or_else(|| ends.iter().copied().find(|e| e.0 != a.0)) else { bail!("select the ends of two splines, or both ends of one") };
	let mut t = c.splines[b.0].clone();
	let s = &mut c.splines[a.0];
	// both ends selected: the one that lies nearer
	let near = |s: &Spline, p: Vec3, last: bool, both: bool| if both { s.points.last().unwrap().co.distance(p) <= s.points[0].co.distance(p) } else { last };
	let bp = if b.1 { t.points.last() } else { t.points.first() }.unwrap().co;
	let alast = near(s, bp, a.1, ends.iter().filter(|e| e.0 == a.0).count() == 2);
	let ap = if alast { s.points.last() } else { s.points.first() }.unwrap().co;
	let blast = near(&t, ap, b.1, ends.iter().filter(|e| e.0 == b.0).count() == 2);
	if !alast {
		flip(s);
	}
	if blast {
		flip(&mut t);
	}
	s.points.extend(t.points);
	c.splines.remove(b.0);
	Ok(json!({ "joined": true }))
}

fn smooth(c: &mut Curve, a: &Smooth) -> Result<Json> {
	picked(c)?;
	for s in &mut c.splines {
		let n = s.points.len();
		for _ in 0..a.repeat {
			let old = s.points.clone();
			for i in 0..n {
				if !old[i].selected || (!s.cyclic && (i == 0 || i + 1 == n)) {
					// ends only follow in their numbers
					if !old[i].selected || n < 2 || a.position && !(a.tilt || a.radius || a.weight) {
						continue;
					}
				}
				let end = !s.cyclic && (i == 0 || i + 1 == n);
				let (l, r) = if !end { (&old[(i + n - 1) % n], &old[(i + 1) % n]) } else { let k = if i == 0 { 1 } else { n - 2 }; (&old[k], &old[k]) };
				let p = &mut s.points[i];
				let mix = |x: f32, a: f32, b: f32, f: f32| x + ((a + b) * 0.5 - x) * f;
				if a.position && !end {
					let to = p.co.lerp((l.co + r.co) * 0.5, a.factor);
					shift(p, to - old[i].co);
				}
				if a.tilt {
					p.tilt = mix(p.tilt, l.tilt, r.tilt, a.factor);
				}
				if a.radius {
					p.radius = mix(p.radius, l.radius, r.radius, a.factor);
				}
				if a.weight {
					p.weight = mix(p.weight, l.weight, r.weight, a.factor);
				}
			}
		}
	}
	done()
}

fn measure(s: &mut Session, a: Which) -> Result<Json> {
	let l = if a.objects.is_empty() { vec![s.active()?] } else { s.targets(&a.objects)? };
	let mut out = Vec::new();
	for o in l {
		let ob = s.doc.objects.get(o).unwrap();
		let Some(c) = super::of_object(&s.doc, o) else { bail!("{} is not a curve", ob.name) };
		let w = s.doc.world_matrix(o);
		let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
		let mut each = Vec::new();
		for l in lines(&c, None) {
			let p: Vec<Vec3> = l.p.iter().map(|p| w.transform_point3(*p)).collect();
			p.iter().for_each(|p| (lo, hi) = (lo.min(*p), hi.max(*p)));
			let mut len: f32 = p.windows(2).map(|w| w[0].distance(w[1])).sum();
			let mut j = json!({ "points": p.len(), "cyclic": l.cyclic });
			if l.cyclic {
				len += p[0].distance(p[p.len() - 1]);
				j["area"] = json!(r3d_core::newell(p.iter().copied()).length() * 0.5);
			}
			j["length"] = json!(len);
			each.push(j);
		}
		out.push(json!({ "name": ob.name, "length": each.iter().map(|e| e["length"].as_f64().unwrap()).sum::<f64>(), "splines": each, "min": lo.to_array(), "max": hi.to_array() }));
	}
	Ok(json!({ "curves": out }))
}

/// Copies of the selected runs as splines of their own.
fn duplicate(c: &mut Curve, d: Vec3) -> usize {
	let mut l: Vec<Spline> = c.splines.iter().flat_map(|s| pieces(s, |p| p.selected)).collect();
	unpick(c);
	l.iter_mut().flat_map(|s| &mut s.points).for_each(|p| shift(p, d));
	let n = l.len();
	c.splines.extend(l);
	n
}
/// Take the selected runs out: what stays, what goes.
fn take(c: &Curve) -> (Vec<Spline>, Vec<Spline>) {
	let mut stay = Vec::new();
	let mut go = Vec::new();
	for s in &c.splines {
		go.extend(pieces(s, |p| p.selected));
		stay.extend(pieces(s, |p| !p.selected));
	}
	(stay, go)
}

pub fn register(r: &mut Registry) {
	r.add::<AddCurve, _, _>("object.add_curve", "Curve", "Add a curve: a basic shape or a line through given points. In edit mode it goes into the curve being edited.", add_curve).menu("Add");
	r.add::<AddText, _, _>("object.add_text", "Text", "Add a 3D text object.", add_text).menu("Add");
	r.add::<SetText, _, _>("text3d.set", "Set Text", "Change the words, the font or the layout of text objects.", set_text).menu("Object");
	r.add::<FontFile, _, _>("font.load", "Load Font", "Load a font file into the document.", |s, a| {
		let id = font(s, &a.path)?;
		Ok(json!({ "name": s.doc.fonts.get(id).map(|f| f.name.clone()) }))
	})
	.menu("Object");
	r.add::<Which, _, _>("curve.measure", "Measure Curve", "Length, enclosed area and bounds of curves in world units.", measure).menu("Object").no_undo();
	macro_rules! cmd {
		($p:ty, $id:expr, $label:expr, $doc:expr, $f:expr) => {
			r.add::<$p, _, _>($id, $label, $doc, |s, a| {
				#[allow(clippy::redundant_closure_call)]
				edit(s, |c, x| ($f)(c, x, a))
			})
			.poll(in_edit_mode)
		};
	}
	cmd!(SelectAll, "curve.select_all", "All", "Select or deselect all points.", |c: &mut Curve, _: &Ctx, a: SelectAll| {
		let any = c.splines.iter().flat_map(|s| &s.points).any(|p| p.selected);
		for p in c.splines.iter_mut().flat_map(|s| &mut s.points).filter(|p| !p.hidden) {
			p.selected = match a.action { Pick::Toggle => !any, Pick::Select => true, Pick::Deselect => false, Pick::Invert => !p.selected };
		}
		done()
	})
	.keys(&["edit:A"])
	.menu("Select");
	cmd!(NoParams, "curve.select_none", "None", "Deselect everything.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		unpick(c);
		done()
	})
	.keys(&["edit:Alt+A"])
	.menu("Select");
	cmd!(NoParams, "curve.select_invert", "Invert", "Select what is not selected.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		c.splines.iter_mut().flat_map(|s| &mut s.points).filter(|p| !p.hidden).for_each(|p| p.selected = !p.selected);
		done()
	})
	.keys(&["edit:Ctrl+I"])
	.menu("Select");
	cmd!(Select, "curve.select", "Select Points", "Select points by number.", |c: &mut Curve, _: &Ctx, a: Select| {
		a.points.iter().try_for_each(|&p| check(c, p))?;
		if a.action == How::Set {
			unpick(c);
		}
		for p in a.points {
			let p = &mut c.splines[p[0]].points[p[1]];
			p.selected = match a.action { How::Set | How::Add => true, How::Remove => false, How::Toggle => !p.selected };
		}
		done()
	});
	cmd!(Linked, "curve.select_linked", "Linked", "Select whole splines.", |c: &mut Curve, _: &Ctx, a: Linked| {
		if let Some(p) = a.point {
			check(c, p)?;
		}
		for (i, s) in c.splines.iter_mut().enumerate() {
			if a.point.map_or_else(|| s.points.iter().any(|p| p.selected), |p| p[0] == i) {
				s.points.iter_mut().filter(|p| !p.hidden).for_each(|p| p.selected = !a.deselect);
			}
		}
		done()
	})
	.keys(&["edit:Ctrl+L"])
	.menu("Select");
	for (id, label, grow) in [("curve.select_more", "More", true), ("curve.select_less", "Less", false)] {
		r.add::<NoParams, _, _>(id, label, if grow { "Select the neighbours too." } else { "Deselect the points at the ends of the selection." }, move |s, _| {
			edit(s, |c, _| {
				for s in &mut c.splines {
					let n = s.points.len();
					let old: Vec<bool> = s.points.iter().map(|p| p.selected).collect();
					for i in 0..n {
						let l = if i > 0 { old[i - 1] } else if s.cyclic { old[n - 1] } else { !grow };
						let r = if i + 1 < n { old[i + 1] } else if s.cyclic { old[0] } else { !grow };
						let p = &mut s.points[i];
						p.selected = !p.hidden && if grow { old[i] || l || r } else { old[i] && l && r };
					}
				}
				done()
			})
		})
		.poll(in_edit_mode)
		.keys(if grow { &["edit:Ctrl+NumpadAdd"] } else { &["edit:Ctrl+NumpadSubtract"] })
		.menu("Select");
	}
	cmd!(Random, "curve.select_random", "Random", "Select a random share of the points.", |c: &mut Curve, _: &Ctx, a: Random| {
		let mut r = crate::testing::Rng(a.seed);
		c.splines.iter_mut().flat_map(|s| &mut s.points).filter(|p| !p.hidden).for_each(|p| p.selected = r.f() < a.ratio);
		done()
	})
	.menu("Select");
	cmd!(Every, "curve.select_nth", "Checker Deselect", "Deselect every nth of the selected points.", |c: &mut Curve, _: &Ctx, a: Every| {
		let n = (a.skip + a.nth).max(1);
		for s in &mut c.splines {
			s.points.iter_mut().filter(|p| p.selected).enumerate().for_each(|(i, p)| p.selected = (i + n - a.offset % n) % n < a.nth);
		}
		done()
	})
	.menu("Select");
	for (id, label, last) in [("curve.select_first", "First", false), ("curve.select_last", "Last", true)] {
		r.add::<End, _, _>(id, label, "Select the point at this end of every spline.", move |s, a| {
			edit(s, |c, _| {
				for s in &mut c.splines {
					if let Some(p) = if last { s.points.last_mut() } else { s.points.first_mut() } {
						p.selected = !a.deselect;
					}
				}
				done()
			})
		})
		.poll(in_edit_mode)
		.menu("Select");
	}
	cmd!(Transform, "curve.transform", "Transform", "Move, turn and scale the selected points, with proportional editing.", |c: &mut Curve, x: &Ctx, a: Transform| transform(c, x, &a)).menu("Curve");
	r.add::<Transform, _, _>("lattice.move", "Transform Points", "Move, turn and scale the selected points of the lattice being edited, with proportional editing.", |s, a| lattice(s, |c, x, _| transform(c, x, &a))).poll(in_lattice).menu("Lattice");
	r.add::<LatticeSelect, _, _>("lattice.select", "Select Points", "Select points of a lattice by their numbers along it.", |s, a| {
		lattice(s, |c, _, d| {
			if let Some(q) = a.points.iter().find(|q| (0..3).any(|i| q[i] >= d[i])) {
				bail!("the lattice has {} x {} x {} points; {q:?} is none of them", d[0], d[1], d[2]);
			}
			if a.action == How::Set {
				unpick(c);
			}
			for q in &a.points {
				let p = &mut c.splines[0].points[q[0] + d[0] * (q[1] + d[1] * q[2])];
				p.selected = match a.action { How::Set | How::Add => true, How::Remove => false, How::Toggle => !p.selected };
			}
			done()
		})
	})
	.poll(in_lattice);
	for (id, label, key, how) in [("lattice.select_all", "All", "lattice:A", Pick::Select), ("lattice.select_none", "None", "lattice:Alt+A", Pick::Deselect), ("lattice.select_invert", "Invert", "lattice:Ctrl+I", Pick::Invert)] {
		r.add::<NoParams, _, _>(id, label, "Select or deselect the points of the lattice.", move |s, _| {
			lattice(s, |c, _, _| {
				c.splines[0].points.iter_mut().for_each(|p| p.selected = match how { Pick::Invert => !p.selected, h => h == Pick::Select });
				done()
			})
		})
		.poll(in_lattice)
		.keys(&[key])
		.menu("Select");
	}
	r.add::<NoParams, _, _>("lattice.make_regular", "Make Regular", "Put the selected points, or all of them, back to where they were.", |s, _| {
		let (_, id) = active_lattice(s)?;
		let l = s.doc.lattices.get(id).unwrap();
		let d = l.dims();
		let rest: Vec<Vec3> = (0..d[0] * d[1] * d[2]).map(|i| l.rest_point(i % d[0], i / d[0] % d[1], i / d[0] / d[1])).collect();
		lattice(s, |c, _, _| {
			let all = !c.splines[0].points.iter().any(|p| p.selected);
			c.splines[0].points.iter_mut().zip(rest).filter(|p| all || p.0.selected).for_each(|(p, r)| p.co = r);
			done()
		})
	})
	.poll(in_lattice)
	.menu("Lattice");
	cmd!(SetPoint, "curve.set_point", "Set Point", "Put a point or one of its handles somewhere. Automatic handles become aligned ones when they are moved.", |c: &mut Curve, x: &Ctx, a: SetPoint| {
		check(c, a.point)?;
		let inv = x.world.inverse();
		let p = &mut c.splines[a.point[0]].points[a.point[1]];
		if let Some(q) = a.co {
			let d = inv.transform_point3(v3(q)) - p.co;
			shift(p, d);
		}
		if let Some(q) = a.left {
			move_handle(p, false, inv.transform_point3(v3(q)));
		}
		if let Some(q) = a.right {
			move_handle(p, true, inv.transform_point3(v3(q)));
		}
		done()
	});
	cmd!(Move, "curve.extrude", "Extrude", "Lengthen the curve from the selected ends; inner points start a branch, and runs of points are copied.", |c: &mut Curve, x: &Ctx, a: Move| extrude(c, x, &a)).keys(&["edit:E"]).drag(Drag::Vector("translate")).menu("Curve");
	cmd!(AddPoint, "curve.add_point", "Add Point", "Lengthen the curve from its selected end to a place, or start a new spline there.", |c: &mut Curve, x: &Ctx, a: AddPoint| add_point(c, x, &a)).keys(&["edit:Ctrl+RightMouse"]).drag(Drag::Point("location")).menu("Curve");
	cmd!(Move, "curve.duplicate", "Duplicate", "Copy the selected points as splines of their own.", |c: &mut Curve, x: &Ctx, a: Move| {
		picked(c)?;
		Ok(json!({ "new": duplicate(c, x.vec(v3(a.translate))) }))
	})
	.keys(&["edit:Shift+D"])
	.drag(Drag::Vector("translate"))
	.menu("Curve");
	cmd!(Cuts, "curve.subdivide", "Subdivide", "Add points between the selected ones; Bezier curves keep their shape.", |c: &mut Curve, _: &Ctx, a: Cuts| {
		picked(c)?;
		let mut n = 0;
		for s in &mut c.splines {
			let on: Vec<bool> = s.points.iter().map(|p| p.selected).collect();
			let k = on.len();
			n += subdivide(s, a.number_cuts.clamp(1, 1000) as usize, |i| on[i] && on[(i + 1) % k]);
		}
		if n == 0 {
			bail!("select at least two neighbouring points");
		}
		Ok(json!({ "new": n }))
	})
	.wheel("number_cuts")
	.menu("Curve/Segments");
	cmd!(Delete, "curve.delete", "Delete", "Delete the selected points, or the segments between them.", |c: &mut Curve, _: &Ctx, a: Delete| delete(c, &a)).keys(&["edit:X", "edit:Delete"]).menu("Curve/Delete");
	cmd!(NoParams, "curve.dissolve", "Dissolve Points", "Remove the selected points and keep the shape as far as possible.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		picked(c)?;
		for s in &mut c.splines {
			while let Some(i) = s.points.iter().position(|p| p.selected) {
				dissolve(s, i);
			}
		}
		done()
	})
	.keys(&["edit:Ctrl+X"])
	.menu("Curve/Delete");
	cmd!(Decimate, "curve.decimate", "Decimate Curve", "Remove the points that matter least to the shape.", |c: &mut Curve, _: &Ctx, a: Decimate| {
		picked(c)?;
		let mut gone = 0;
		for s in &mut c.splines {
			let n = s.points.iter().filter(|p| p.selected).count();
			let mut k = n - (n as f32 * a.ratio.clamp(0.0, 1.0)).round() as usize;
			let price = |s: &Spline, i: usize| if s.points[i].selected { cost(s, i) } else { f32::MAX };
			let mut l: Vec<f32> = (0..s.points.len()).map(|i| price(s, i)).collect();
			while k > 0 {
				let Some((i, &e)) = l.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)) else { break };
				if e == f32::MAX {
					break;
				}
				dissolve(s, i);
				l.remove(i);
				let m = l.len();
				for j in [i + m - 2, i + m - 1, i, i + 1] {
					l[j % m] = price(s, j % m);
				}
				k -= 1;
				gone += 1;
			}
		}
		Ok(json!({ "removed": gone }))
	})
	.menu("Curve");
	cmd!(NoParams, "curve.make_segment", "Make Segment", "Join two selected ends, or close a spline whose ends are both selected.", |c: &mut Curve, _: &Ctx, _: NoParams| make_segment(c)).keys(&["edit:F"]).menu("Curve");
	cmd!(Flag, "curve.cyclic_toggle", "Toggle Cyclic", "Close or open the selected splines.", |c: &mut Curve, _: &Ctx, a: Flag| {
		picked(c)?;
		let mut n = 0;
		for s in c.splines.iter_mut().filter(|s| s.points.iter().any(|p| p.selected)) {
			s.cyclic = a.value.unwrap_or(!s.cyclic) && s.points.len() > 1;
			// a closed one is the same all round
			s.endpoint = !s.cyclic;
			n += s.cyclic as usize;
		}
		Ok(json!({ "closed": n }))
	})
	.keys(&["edit:Alt+C"])
	.menu("Curve");
	cmd!(NoParams, "curve.switch_direction", "Switch Direction", "Turn the selected splines round, so that they begin where they ended.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		picked(c)?;
		c.splines.iter_mut().filter(|s| s.points.iter().any(|p| p.selected)).for_each(flip);
		done()
	})
	.menu("Curve/Segments");
	cmd!(Handles, "curve.handle_type_set", "Set Handle Type", "Free, aligned, vector (straight) or automatic handles.", |c: &mut Curve, _: &Ctx, a: Handles| {
		for i in picked(c)? {
			let p = &mut c.splines[i.0].points[i.1];
			if a.side != "right" {
				p.left_type = a.kind;
			}
			if a.side != "left" {
				p.right_type = a.kind;
			}
		}
		done()
	})
	.keys(&["edit:V"])
	.menu("Curve/Control Points");
	cmd!(NoParams, "curve.normals_make_consistent", "Recalculate Handles", "Give the selected points automatic handles.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		for i in picked(c)? {
			let p = &mut c.splines[i.0].points[i.1];
			(p.left_type, p.right_type) = (CurveHandle::Auto, CurveHandle::Auto);
		}
		c.splines.iter_mut().for_each(fix_handles);
		done()
	})
	.keys(&["edit:Shift+N"])
	.menu("Curve/Control Points");
	cmd!(Kind, "curve.spline_type_set", "Set Spline Type", "Poly, Bezier, NURBS or Catmull-Rom.", |c: &mut Curve, _: &Ctx, a: Kind| {
		picked(c)?;
		for s in c.splines.iter_mut().filter(|s| s.points.iter().any(|p| p.selected) && s.kind != a.kind) {
			if a.kind == SplineKind::Bezier {
				let h = if s.kind == SplineKind::Poly { CurveHandle::Vector } else { CurveHandle::Auto };
				s.points.iter_mut().for_each(|p| (p.left_type, p.right_type) = (h, h));
			}
			s.kind = a.kind;
		}
		done()
	})
	.menu("Curve");
	cmd!(Tilt, "curve.tilt", "Tilt", "Turn the surface about the curve at the selected points.", |c: &mut Curve, _: &Ctx, a: Tilt| {
		for i in picked(c)? {
			let t = &mut c.splines[i.0].points[i.1].tilt;
			*t = a.value.map_or(*t + a.angle.to_radians(), f32::to_radians);
		}
		done()
	})
	.keys(&["edit:Ctrl+T"])
	.drag(Drag::Angle("angle"))
	.menu("Curve/Control Points");
	cmd!(NoParams, "curve.tilt_clear", "Clear Tilt", "Set the tilt of the selected points to 0.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		for i in picked(c)? {
			c.splines[i.0].points[i.1].tilt = 0.0;
		}
		done()
	})
	.keys(&["edit:Alt+T"])
	.menu("Curve/Control Points");
	cmd!(Radius, "curve.radius", "Radius", "Thickness of the bevel at the selected points.", |c: &mut Curve, _: &Ctx, a: Radius| {
		for i in picked(c)? {
			let r = &mut c.splines[i.0].points[i.1].radius;
			*r = a.value.unwrap_or(*r * a.factor).max(0.0);
		}
		done()
	})
	.keys(&["edit:Alt+S"])
	.drag(Drag::Factor("factor"))
	.menu("Curve/Control Points");
	cmd!(Weight, "curve.weight", "Weight", "Pull of the selected points on a NURBS curve.", |c: &mut Curve, _: &Ctx, a: Weight| {
		for i in picked(c)? {
			c.splines[i.0].points[i.1].weight = a.value.max(1e-4);
		}
		done()
	})
	.menu("Curve/Control Points");
	cmd!(Smooth, "curve.smooth", "Smooth", "Even out the selected points: their places, tilt, radius or weight.", |c: &mut Curve, _: &Ctx, a: Smooth| smooth(c, &a)).menu("Curve/Control Points");
	cmd!(Flag, "curve.shade_smooth", "Shade Smooth", "Smooth or flat shading of the selected splines.", |c: &mut Curve, _: &Ctx, a: Flag| {
		picked(c)?;
		c.splines.iter_mut().filter(|s| s.points.iter().any(|p| p.selected)).for_each(|s| s.smooth = a.value.unwrap_or(!s.smooth));
		done()
	})
	.menu("Curve");
	cmd!(Material, "curve.assign_material", "Assign Material", "Give the selected splines this material slot.", |c: &mut Curve, _: &Ctx, a: Material| {
		picked(c)?;
		c.splines.iter_mut().filter(|s| s.points.iter().any(|p| p.selected)).for_each(|s| s.material = a.slot.max(0));
		done()
	})
	.menu("Curve");
	cmd!(NoParams, "curve.split", "Split", "Detach the selected points into splines of their own.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		picked(c)?;
		let (mut a, b) = take(c);
		a.extend(b);
		c.splines = a;
		done()
	})
	.keys(&["edit:Y"])
	.menu("Curve");
	r.add::<NoParams, _, _>("curve.separate", "Separate", "Move the selected points into a new object.", |s, _| {
		let (o, id) = active(s)?;
		let mut c = s.doc.curves.get(id).unwrap().clone();
		picked(&c)?;
		let (stay, go) = take(&c);
		c.splines = stay;
		let new = Curve { splines: go, ..c.clone() };
		c.splines.iter_mut().for_each(fix_handles);
		*s.doc.curves.get_mut(id).unwrap() = c;
		let mut b = s.doc.objects.get(o).unwrap().clone();
		b.data = Some(s.doc.add(new).into());
		let n = s.doc.spawn(b, None);
		Ok(json!({ "name": s.doc.objects.get(n).unwrap().name }))
	})
	.poll(in_edit_mode)
	.keys(&["edit:P"])
	.menu("Curve");
	cmd!(Flag, "curve.hide", "Hide", "Hide the selected points. `value` false hides what is not selected.", |c: &mut Curve, _: &Ctx, a: Flag| {
		for p in c.splines.iter_mut().flat_map(|s| &mut s.points).filter(|p| p.selected == a.value.unwrap_or(true)) {
			(p.hidden, p.selected) = (true, false);
		}
		done()
	})
	.keys(&["edit:H"])
	.menu("Curve/Show/Hide");
	cmd!(NoParams, "curve.reveal", "Reveal", "Show hidden points and select them.", |c: &mut Curve, _: &Ctx, _: NoParams| {
		for p in c.splines.iter_mut().flat_map(|s| &mut s.points).filter(|p| p.hidden) {
			(p.hidden, p.selected) = (false, true);
		}
		done()
	})
	.keys(&["edit:Alt+H"])
	.menu("Curve/Show/Hide");
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::session;
	#[test]
	fn one_handle() {
		let mut s = curve("bezier");
		s.run("curve.select", json!({ "points": [[0, 0]] })).unwrap();
		let p = |s: &Session| s.doc.curves.iter().next().unwrap().1.splines[0].points[0].clone();
		let a = p(&s);
		s.run("curve.transform", json!({ "handle": "right", "translate": [0, 0, 1] })).unwrap();
		let b = p(&s);
		assert!(a.co == b.co && (b.right - a.right - Vec3::Z).length() < 1e-5 && b.left.z < 0.0 && b.right_type == CurveHandle::Aligned, "{b:?}");
	}
	#[test]
	fn points_of_a_lattice() {
		let mut s = session(&crate::prim::cube(1.0));
		s.mode = Mode::Object;
		s.run("object.add_lattice", json!({})).unwrap();
		s.run("mode.set", json!({ "mode": "edit" })).unwrap();
		s.run("lattice.select", json!({ "points": [[0, 0, 1], [1, 0, 1]] })).unwrap();
		s.run("lattice.move", json!({ "translate": [0, 0, 1] })).unwrap();
		let l = |s: &Session| s.doc.lattices.iter().next().unwrap().1.clone();
		let p = l(&s);
		assert!(p.points[4].z > p.points[6].z + 0.1 && p.selected.iter().filter(|x| **x != 0).count() == 2);
		s.run("lattice.make_regular", json!({})).unwrap();
		assert_eq!(l(&s).points[4], l(&s).rest_point(0, 0, 1));
	}
	fn curve(kind: &str) -> Session {
		let mut s = session(&crate::prim::cube(1.0));
		s.mode = Mode::Object;
		s.run("object.add_curve", json!({ "kind": kind })).unwrap();
		s.run("mode.set", json!({ "mode": "edit" })).unwrap();
		s
	}
	fn get(s: &Session) -> Curve {
		s.doc.curves.get(active(s).unwrap().1).unwrap().clone()
	}
	fn length(s: &mut Session) -> f64 {
		s.run("curve.measure", Json::Null).unwrap()["curves"][0]["length"].as_f64().unwrap()
	}
	#[test]
	fn shapes_have_their_length() {
		let tau = std::f64::consts::TAU;
		let mut s = session(&crate::prim::cube(1.0));
		for (p, want) in [
			(json!({ "kind": "circle" }), tau),
			(json!({ "kind": "nurbs_circle", "radius": 2.0 }), tau * 2.0),
			(json!({ "kind": "arc", "angle": 90.0 }), tau / 4.0),
			(json!({ "kind": "rectangle", "size": [2.0, 4.0] }), 12.0),
			(json!({ "kind": "rectangle", "size": [2.0, 4.0], "corner_radius": 0.5 }), 8.0 + tau * 0.5),
			(json!({ "kind": "polygon", "sides": 6 }), 6.0),
			(json!({ "kind": "path" }), 4.0),
			(json!({ "kind": "helix", "turns": 2.0, "height": 1.0 }), ((tau * 2.0).powi(2) + 1.0).sqrt()),
			(json!({ "kind": "points", "spline": "poly", "cyclic": true, "points": [[0, 0, 0], [3, 0, 0], [3, 4, 0]] }), 12.0),
		] {
			s.mode = Mode::Object;
			s.run("object.add_curve", p.clone()).unwrap();
			let l = length(&mut s);
			assert!((l - want).abs() < want * 0.004, "{p}: {l} instead of {want}");
		}
	}
	#[test]
	fn cutting_keeps_the_shape() {
		for kind in ["bezier", "circle", "star", "poly", "arc", "helix"] {
			let mut s = curve(kind);
			let (l, n) = (length(&mut s), get(&s).splines[0].points.len());
			let r = s.run("curve.subdivide", json!({ "number_cuts": 3 })).unwrap();
			let c = get(&s);
			assert_eq!(r["new"], json!(if c.splines[0].cyclic { 3 * n } else { 3 * (n - 1) }), "{kind}");
			let k = length(&mut s);
			assert!((k - l).abs() < l * 0.01, "{kind} {k} {l}");
			// and taking the new points out again
			let l: Vec<[usize; 2]> = (0..c.splines[0].points.len()).filter(|i| i % 4 != 0).map(|i| [0, i]).collect();
			s.run("curve.select", json!({ "points": l })).unwrap();
			s.run("curve.dissolve", Json::Null).unwrap();
			assert_eq!(get(&s).splines[0].points.len(), n);
			let e = length(&mut s);
			assert!((e - k).abs() < k * 0.03, "{kind} {e} {k}");
		}
		let mut s = curve("circle");
		s.run("curve.subdivide", json!({ "number_cuts": 7 })).unwrap();
		s.run("curve.decimate", json!({ "ratio": 0.25 })).unwrap();
		assert_eq!(get(&s).splines[0].points.len(), 8);
		assert!((length(&mut s) - std::f64::consts::TAU).abs() < 0.03);
	}
	#[test]
	fn points_come_and_go() {
		let mut s = curve("line");
		s.run("curve.select", json!({ "points": [[0, 1]] })).unwrap();
		s.run("curve.extrude", json!({ "translate": [0, 2, 0] })).unwrap();
		assert!((length(&mut s) - 4.0).abs() < 1e-5);
		s.run("curve.add_point", json!({ "location": [1, 2, 3] })).unwrap();
		assert!((length(&mut s) - 7.0).abs() < 1e-5);
		// an inner point starts a branch
		s.run("curve.select", json!({ "points": [[0, 1]] })).unwrap();
		s.run("curve.extrude", json!({ "translate": [1, 0, 0] })).unwrap();
		assert_eq!(get(&s).splines.len(), 2);
		assert!((length(&mut s) - 8.0).abs() < 1e-5);
		// segments: the middle one goes
		s.run("curve.select", json!({ "points": [[0, 1], [0, 2]] })).unwrap();
		s.run("curve.delete", json!({ "kind": "segments" })).unwrap();
		let c = get(&s);
		assert_eq!((c.splines.len(), c.splines[0].points.len()), (3, 2));
		// and comes back
		s.run("curve.select", json!({ "points": [[0, 1], [1, 0]] })).unwrap();
		s.run("curve.make_segment", Json::Null).unwrap();
		assert_eq!(get(&s).splines[0].points.len(), 4);
		assert!((length(&mut s) - 8.0).abs() < 1e-5);
		s.run("curve.select", json!({ "points": [[0, 0], [0, 3]] })).unwrap();
		s.run("curve.make_segment", Json::Null).unwrap();
		assert!(get(&s).splines[0].cyclic);
		s.run("curve.separate", Json::Null).unwrap();
		assert_eq!(get(&s).splines.iter().map(|s| s.points.len()).sum::<usize>(), 4);
		s.run("curve.select_all", json!({ "action": "select" })).unwrap();
		s.run("curve.delete", Json::Null).unwrap();
		assert!(get(&s).splines.is_empty());
		assert!(s.run("curve.extrude", Json::Null).is_err());
	}
	#[test]
	fn points_move_like_vertices() {
		let mut s = curve("circle");
		s.run("curve.transform", json!({ "scale": [2, 2, 2] })).unwrap();
		assert!((length(&mut s) - 2.0 * std::f64::consts::TAU).abs() < 0.01);
		s.run("curve.select", json!({ "points": [[0, 0]] })).unwrap();
		s.run("curve.transform", json!({ "axis": [0, 0, 1], "angle": 90.0 })).unwrap();
		let p = &get(&s).splines[0].points[0];
		assert!(p.left_type == CurveHandle::Aligned && (p.right - p.co).normalize().distance(-Vec3::X) < 1e-4);
		s.run("curve.transform", json!({ "translate": [0, 0, 1], "proportional": true, "size": 3.0, "falloff": "linear" })).unwrap();
		let z: Vec<f32> = get(&s).splines[0].points.iter().map(|p| p.co.z).collect();
		assert!((z[0] - 1.0).abs() < 1e-5 && (z[1] - (1.0 - 8f32.sqrt() / 3.0)).abs() < 1e-3 && z[2] == 0.0, "{z:?}");
		for (id, p) in [("curve.tilt", json!({ "angle": 45 })), ("curve.radius", json!({ "factor": 2 })), ("curve.smooth", json!({ "tilt": true })), ("curve.switch_direction", Json::Null), ("curve.duplicate", json!({ "translate": [1, 0, 0] })), ("curve.select_more", Json::Null), ("curve.split", Json::Null), ("curve.handle_type_set", json!({ "kind": "vector" })), ("curve.spline_type_set", json!({ "kind": "nurbs" })), ("curve.hide", Json::Null), ("curve.reveal", Json::Null), ("curve.select_linked", Json::Null), ("curve.set_point", json!({ "point": [0, 0], "left": [0, 0, 0] })), ("curve.select_nth", Json::Null), ("curve.select_less", Json::Null), ("curve.select_random", Json::Null)] {
			s.run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"));
			assert!(get(&s).splines.iter().flat_map(|s| &s.points).all(|p| p.co.is_finite() && p.left.is_finite() && p.right.is_finite()), "{id}");
		}
	}
	#[test]
	fn text_objects() {
		let mut s = session(&crate::prim::cube(1.0));
		s.run("object.add_text", json!({ "text": "Hi", "extrude": 0.1 })).unwrap();
		let g = |s: &Session| super::super::geometry(&s.doc, active(s).unwrap().1.into()).unwrap().mesh.unwrap();
		let a = crate::testing::volume(&g(&s));
		assert!(a > 0.0 && crate::testing::closed(&g(&s)));
		s.run("text3d.set", json!({ "text": "Hi Hi" })).unwrap();
		assert!((crate::testing::volume(&g(&s)) - 2.0 * a).abs() < 1e-3);
		s.run("mode.set", json!({ "mode": "edit" })).unwrap();
		assert!(format!("{:#}", s.run("curve.extrude", Json::Null).unwrap_err()).contains("text"));
	}
}
