//! What is done to the whole surface at once: filters, masks, face sets, hiding, shapes drawn over the view, cutting,
//! new meshes.
use super::brush::{self, Settings};
use super::{Goal, Sculpt, masks, target};
use crate::multires;
use crate::shape::Shape;
use crate::stroke::{copies, random};
use anyhow::{Result, bail};
use glam::{Mat3, Vec2, Vec3};
use r3d_core::{AttrData, Attribute, Domain, Id, Mesh, Object, Registry, Session, attr};
use r3d_geom::bvh::Tris;
use r3d_geom::mods::boolean::{self, Op, boolean};
use r3d_geom::mods::{generate, remesh};
use r3d_geom::voxel::Place;
use r3d_geom::{edit, flat};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

macro_rules! kinds {
	($($(#[$m:meta])* $n:ident $list:ident { $($(#[$d:meta])* $k:ident $id:literal $label:literal),* $(,)? })*) => {
		$(
			$(#[$m])*
			#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
			#[serde(rename_all = "snake_case")]
			pub enum $n { #[default] $($(#[$d])* $k),* }
			pub const $list: &[(&str, &str)] = &[$(($id, $label)),*];
		)*
	};
}
kinds! {
	FilterKind FILTERS {
		Smooth "smooth" "Smooth",
		/// Smooth without losing volume
		SurfaceSmooth "surface_smooth" "Surface Smooth",
		Inflate "inflate" "Inflate",
		/// Spread the vertices evenly
		Relax "relax" "Relax",
		/// Straighten the borders of face sets
		RelaxSets "relax_sets" "Relax Face Sets",
		/// Bring out edges and folds
		Sharpen "sharpen" "Sharpen",
		Random "random" "Randomize",
		Scale "scale" "Scale",
		/// Towards a ball
		Sphere "sphere" "Sphere",
	}
	MaskOp MASK_OPS {
		/// Everything gets `value`
		Fill "fill" "Fill",
		Clear "clear" "Clear",
		Invert "invert" "Invert",
		Blur "blur" "Blur",
		Sharpen "sharpen" "Sharpen",
		Grow "grow" "Grow",
		Shrink "shrink" "Shrink",
		MoreContrast "more_contrast" "Increase Contrast",
		LessContrast "less_contrast" "Decrease Contrast",
	}
	SetsFrom SETS_FROM {
		/// A new set of everything that is masked
		Masked "masked" "Masked",
		/// One set of all that is visible
		Visible "visible" "Visible",
		/// Every loose piece its own set
		Parts "parts" "Loose Parts",
		Materials "materials" "Materials",
		/// Borders where faces meet at more than `angle`
		Normals "normals" "Face Normals",
		Seams "seams" "UV Seams",
		Sharp "sharp" "Sharp Edges",
		/// A new set of the faces selected in edit mode
		Selection "selection" "Selection",
		/// No sets any more
		None "none" "None",
	}
	SetOp SET_OPS {
		Grow "grow" "Grow",
		Shrink "shrink" "Shrink",
		/// Mask everything but the set
		Isolate "isolate" "Mask All Others",
	}
	Hide HIDES {
		/// The set `face_set`
		Set "set" "Face Set",
		/// Everything but the set
		Others "others" "All but Face Set",
		Masked "masked" "Masked",
		Unmasked "unmasked" "Unmasked",
		Invert "invert" "Invert Visible",
		/// Show everything
		Nothing "nothing" "Show All",
	}
	Shaped SHAPES {
		Mask "mask" "Mask",
		Unmask "unmask" "Clear Mask",
		FaceSet "face_set" "Face Set",
		Hide "hide" "Hide",
		/// Hide everything else
		ShowOnly "show_only" "Show Only",
		/// Cut off what lies inside
		Trim "trim" "Trim",
		/// Keep only what lies inside
		Keep "keep" "Keep Inside",
		/// Add the shape as a solid
		Add "add" "Add",
		/// Press what lies beyond the line flat
		Project "project" "Line Project",
	}
	Outline OUTLINES {
		/// Points of a closed line
		Polygon "polygon" "Polygon",
		/// Two points: everything to the right of the line from the first to the second one
		Line "line" "Line",
	}
	Extract EXTRACTS {
		Mask "mask" "Mask",
		Set "set" "Face Set",
	}
}

params! {
	#[derive(serde::Serialize, PartialEq)]
	pub struct Filter {
		/// Name of the object; empty = the active one
		object: String,
		kind: FilterKind,
		/// For smooth, relax, sharpen and sphere the share of the way; for inflate and random the distance in units of the object; for scale 0.1 makes it a tenth larger
		strength: f32 = 1.0,
		iterations: u32 = 1,
		/// Axes along which vertices may move
		axes: [bool; 3] = [true; 3],
		/// Only this face set
		face_set: Option<i32>,
		/// Leave open edges alone
		auto_border: bool,
		/// Leave the borders of face sets alone
		auto_set_border: bool,
		/// Only valleys (up to 1) or only ridges (down to -1)
		auto_cavity: f32,
		seed: u32,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct MaskAll {
		object: String,
		op: MaskOp,
		/// For fill: 0 = free, 1 = protected
		value: f32 = 1.0,
		iterations: u32 = 1,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Cavity {
		object: String,
		strength: f32 = 1.0,
		/// Rounds of blurring
		blur: u32 = 1,
		/// Mask ridges instead of valleys
		invert: bool,
		/// Keep the mask that is there and add to it
		add: bool,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Sets {
		object: String,
		from: SetsFrom,
		/// For normals, in degrees
		angle: f32 = 30.0,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct SetEdit {
		object: String,
		op: SetOp,
		/// Number of the set
		face_set: i32,
		iterations: u32 = 1,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Hiding {
		object: String,
		what: Hide,
		/// Number of the set, for `set` and `others`
		face_set: i32 = 1,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Gesture {
		object: String,
		what: Shaped,
		outline: Outline,
		/// Points of the outline, in the space of the object; only where they lie on the screen counts
		points: Vec<[f32; 3]>,
		/// Where one looks from, in the space of the object
		eye: Option<[f32; 3]>,
		/// The direction of sight, for a view without perspective
		sight: Option<[f32; 3]>,
		/// Only what faces the viewer
		front: bool,
		/// Do the same mirrored along X, Y, Z
		mirror: [bool; 3],
		/// For mask and project: how much, 0 to 1
		strength: f32 = 1.0,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Extracting {
		object: String,
		from: Extract,
		/// Number of the set, for `set`
		face_set: i32 = 1,
		/// Mask from which a face counts
		threshold: f32 = 0.5,
		/// Thickness of the new piece, in units of the object; 0 = a sheet
		thickness: f32 = 0.05,
		/// Rounds of smoothing for the ragged border
		smooth: u32 = 4,
		/// Name of the new object
		name: String,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Remesh {
		object: String,
		/// Size of the cells; 0 = a hundredth of the size of the object
		voxel: f32,
		/// Draw the new vertices back to the old surface, so that details stay
		project: bool = true,
		/// Fewer faces where the surface is flat (0 to 1); gives triangles
		adaptivity: f32,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Detail {
		object: String,
		/// Length of the edges, in units of the object
		detail: f32,
		refine: brush::Refine,
	}
}

/// Open, change, write back.
fn work<R>(s: &mut Session, object: &str, f: impl FnOnce(&mut Sculpt) -> Result<R>) -> Result<R> {
	let (o, id) = target(s, object)?;
	let mut m = Sculpt::open(s, o, id)?;
	m.shape.begin();
	m.shape.auto = Vec::new();
	let r = f(&mut m);
	m.write(&mut s.doc, true);
	m.close(s);
	r
}
fn all_leaves(s: &Shape) -> Vec<u32> {
	(0..s.leaves.len() as u32).collect()
}

pub fn filter(s: &mut Session, a: Filter) -> Result<Json> {
	work(s, &a.object, |m| {
		let auto = Settings { auto_border: a.auto_border, auto_set_border: a.auto_set_border, auto_cavity: a.auto_cavity, ..Default::default() };
		m.shape.auto = masks::auto(&m.shape, &auto, &[], 0);
		let leaves = all_leaves(&m.shape);
		m.shape.keep(&leaves);
		let axes = Vec3::from(a.axes.map(|x| x as u8 as f32));
		let (lo, hi) = m.shape.bounds();
		let mid = (lo + hi) * 0.5;
		let rounds = a.iterations.clamp(1, 1000);
		let every = a.strength / if matches!(a.kind, FilterKind::Inflate | FilterKind::Random | FilterKind::Scale) { rounds as f32 } else { 1.0 };
		for k in 0..rounds {
			let sh = &m.shape;
			let free = |v: u32| {
				let on = a.face_set.is_none_or(|f| sh.rings.of(v).iter().any(|c| sh.set_of(sh.face_of(*c)) == f)) && !sh.vert_hidden(v);
				if !on { 0.0 } else { (1.0 - sh.mask_at(v)) * if sh.auto.is_empty() { 1.0 } else { sh.auto[v as usize] } }
			};
			let part = a.strength.clamp(0.0, 1.0);
			let l = match a.kind {
				FilterKind::SurfaceSmooth => brush::even_keeping(sh, &leaves, 1.0, |v| free(v) * part),
				FilterKind::Sharpen => {
					// what differs from a smoother version is made larger
					let mut soft = sh.pos.clone();
					for _ in 0..4 {
						soft = (0..sh.verts() as u32).into_par_iter().with_min_len(4096).map(|v| soft[v as usize].lerp(brush::mean(sh, v, |u| soft[u as usize]), 0.8)).collect();
					}
					sh.each(&leaves, |v| {
						let q = sh.pos[v as usize];
						let d = q - soft[v as usize];
						Some(q + d * free(v) * a.strength * 0.5)
					})
				}
				kind => sh.each(&leaves, |v| {
					let w = free(v);
					if w <= 0.0 {
						return None;
					}
					let (q, n) = (sh.pos[v as usize], sh.nrm[v as usize]);
					Some(q + w * match kind {
						FilterKind::Smooth => (brush::mean(sh, v, |u| sh.pos[u as usize]) - q) * part,
						FilterKind::Relax => { let d = brush::mean(sh, v, |u| sh.pos[u as usize]) - q; (d - n * d.dot(n)) * part }
						FilterKind::RelaxSets => {
							if !masks::on_set_border(sh, v) {
								return None;
							}
							let (mut sum, mut n) = (Vec3::ZERO, 0);
							sh.around(v, |u| if masks::on_set_border(sh, u) { sum += sh.pos[u as usize]; n += 1; });
							if n == 0 { Vec3::ZERO } else { (sum / n as f32 - q) * part }
						}
						FilterKind::Inflate => n * every,
						FilterKind::Random => n * (random(v, a.seed ^ k.wrapping_mul(7919)) * 2.0 - 1.0) * every,
						FilterKind::Scale => q * every,
						FilterKind::Sphere => (mid + (q - mid).normalize_or(n) * (hi - lo).max_element() * 0.5 - q) * part,
						FilterKind::SurfaceSmooth | FilterKind::Sharpen => Vec3::ZERO,
					})
				}),
			};
			let l: Vec<(u32, Vec3)> = if axes == Vec3::ONE { l } else { l.into_iter().map(|(v, p)| { let q = m.shape.pos[v as usize]; (v, q + (p - q) * axes) }).collect() };
			m.put(&l);
		}
		m.shape.auto = Vec::new();
		Ok(json!({ "vertices": m.shape.verts() }))
	})
}
pub fn mask(s: &mut Session, a: MaskAll) -> Result<Json> {
	work(s, &a.object, |m| {
		let n = m.shape.verts();
		let mut l = if m.shape.mask.is_empty() { vec![0.0; n] } else { m.shape.mask.clone() };
		for _ in 0..a.iterations.clamp(1, 1000) {
			l = match a.op {
				MaskOp::Fill => vec![a.value.clamp(0.0, 1.0); n],
				MaskOp::Clear => vec![0.0; n],
				MaskOp::Invert => l.iter().map(|x| 1.0 - x).collect(),
				MaskOp::Blur => masks::blur(&m.shape, &l),
				MaskOp::Sharpen => { let b = masks::blur(&m.shape, &l); l.iter().zip(b).map(|(x, b)| (x + (x - b) * 1.5).clamp(0.0, 1.0)).collect() }
				MaskOp::Grow => masks::grow(&m.shape, &l),
				MaskOp::Shrink => masks::shrink(&m.shape, &l),
				MaskOp::MoreContrast => l.iter().map(|x| ((x - 0.5) * 1.3 + 0.5).clamp(0.0, 1.0)).collect(),
				MaskOp::LessContrast => l.iter().map(|x| (x - 0.5) / 1.3 + 0.5).collect(),
			};
			if matches!(a.op, MaskOp::Fill | MaskOp::Clear | MaskOp::Invert) {
				break;
			}
		}
		let sum: f64 = l.iter().map(|x| *x as f64).sum();
		// hidden parts keep theirs
		if !m.shape.hidden.is_empty() && !m.shape.mask.is_empty() {
			let old = &m.shape.mask;
			l = l.into_par_iter().enumerate().map(|(v, x)| if m.shape.vert_hidden(v as u32) { old[v] } else { x }).collect();
		}
		m.put_whole_mask(l);
		Ok(json!({ "masked": sum / n as f64 }))
	})
}
pub fn cavity(s: &mut Session, a: Cavity) -> Result<Json> {
	work(s, &a.object, |m| {
		let sh = &m.shape;
		// a wide look: the mean of what the neighbours say as well
		let mut l: Vec<f32> = (0..sh.verts() as u32).into_par_iter().with_min_len(4096).map(|v| masks::cavity(sh, v)).collect();
		for _ in 0..a.blur.min(100) {
			l = masks::blur(sh, &l);
		}
		let k = a.strength * if a.invert { -6.0 } else { 6.0 };
		let l = l.iter().enumerate().map(|(v, c)| (c * k).clamp(0.0, 1.0).max(if a.add { sh.mask_at(v as u32) } else { 0.0 })).collect();
		m.put_whole_mask(l);
		Ok(json!({}))
	})
}
/// Faces that hang together over edges for which `cut` does not hold get one number.
fn regions(m: &Mesh, cut: impl Fn(u32) -> bool) -> Vec<i32> {
	let mut up: Vec<u32> = (0..m.faces() as u32).collect();
	fn root(up: &mut [u32], mut a: u32) -> u32 {
		while up[a as usize] != a {
			up[a as usize] = up[up[a as usize] as usize];
			a = up[a as usize];
		}
		a
	}
	let mut first = vec![u32::MAX; m.edges.len()];
	for f in 0..m.faces() {
		for c in m.face_range(f) {
			let e = m.corner_edges[c];
			let g = std::mem::replace(&mut first[e as usize], f as u32);
			if g != u32::MAX && !cut(e) {
				let (a, b) = (root(&mut up, g), root(&mut up, f as u32));
				up[a.max(b) as usize] = a.min(b);
			}
		}
	}
	let mut id = vec![0; m.faces()];
	let mut n = 0;
	for f in 0..m.faces() as u32 {
		let r = root(&mut up, f);
		if id[r as usize] == 0 {
			n += 1;
			id[r as usize] = n;
		}
		id[f as usize] = id[r as usize];
	}
	id
}
pub fn sets(s: &mut Session, a: Sets) -> Result<Json> {
	let (o, id) = target(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap().clone();
	if matches!(a.from, SetsFrom::Masked | SetsFrom::Visible) {
		return work(s, &a.object, |w| {
			let sh = &w.shape;
			let l: Vec<u32> = (0..sh.faces() as u32).filter(|&f| !sh.is_hidden(f) && (a.from == SetsFrom::Visible || sh.face(f).iter().map(|v| sh.mask_at(*v)).sum::<f32>() > 0.5 * sh.face(f).len() as f32)).collect();
			if l.is_empty() {
				bail!("nothing is masked");
			}
			let k = w.new_set();
			w.set_faces(&l, k);
			Ok(json!({ "face_set": k, "faces": l.len() }))
		});
	}
	let l: Vec<i32> = match a.from {
		SetsFrom::Parts => regions(&m, |_| false),
		SetsFrom::Materials => (0..m.faces()).map(|f| m.material_of(f) as i32 + 1).collect(),
		SetsFrom::Normals => {
			let n: Vec<Vec3> = (0..m.faces()).map(|f| m.face_normal(f)).collect();
			let k = a.angle.to_radians().cos();
			let mut ef = vec![[u32::MAX; 2]; m.edges.len()];
			for f in 0..m.faces() {
				for c in m.face_range(f) {
					let e = &mut ef[m.corner_edges[c] as usize];
					let i = (e[0] != u32::MAX) as usize;
					e[i] = f as u32;
				}
			}
			regions(&m, |e| { let [a, b] = ef[e as usize]; b != u32::MAX && n[a as usize].dot(n[b as usize]) < k })
		}
		SetsFrom::Seams | SetsFrom::Sharp => {
			let name = if a.from == SetsFrom::Seams { attr::SEAM } else { attr::SHARP_EDGE };
			let Some(b) = m.bools(name) else { bail!("no edge is marked") };
			regions(&m, |e| b[e as usize] != 0)
		}
		SetsFrom::Selection => {
			let Some(b) = m.bools(attr::SEL_FACE).filter(|b| b.contains(&1)) else { bail!("no face is selected") };
			let old = m.ints(attr::FACE_SET);
			let k = old.map_or(1, |x| x.iter().copied().max().unwrap_or(1)) + 1;
			b.iter().enumerate().map(|(f, x)| if *x != 0 { k } else { old.map_or(1, |o| o[f]) }).collect()
		}
		_ => {
			s.doc.meshes.get_mut(id).unwrap().attrs.remove(attr::FACE_SET);
			return Ok(json!({ "face_sets": 1 }));
		}
	};
	let n = l.iter().collect::<BTreeSet<_>>().len();
	s.doc.meshes.get_mut(id).unwrap().set_attr(attr::FACE_SET, Domain::Face, AttrData::I32(l.into()));
	let _ = o;
	Ok(json!({ "face_sets": n }))
}
pub fn edit_set(s: &mut Session, a: SetEdit) -> Result<Json> {
	work(s, &a.object, |m| {
		let k = a.face_set;
		for _ in 0..if a.op == SetOp::Isolate { 0 } else { a.iterations.clamp(1, 1000) } {
			let sh = &m.shape;
			let l: Vec<(u32, i32)> = (0..sh.faces() as u32)
				.into_par_iter()
				.with_min_len(4096)
				.filter_map(|f| {
					if (sh.set_of(f) == k) == (a.op == SetOp::Grow) {
						return None;
					}
					let near = |want: bool| sh.face(f).iter().flat_map(|v| sh.rings.of(*v)).map(|c| sh.set_of(sh.face_of(*c))).find(|x| (*x == k) == want);
					if a.op == SetOp::Grow { near(true) } else { near(false) }.map(|x| (f, x))
				})
				.collect();
			for (f, x) in l {
				m.set_faces(&[f], x);
			}
		}
		if a.op == SetOp::Isolate {
			let sh = &m.shape;
			let l = (0..sh.verts() as u32).into_par_iter().with_min_len(4096).map(|v| if sh.rings.of(v).iter().any(|c| sh.set_of(sh.face_of(*c)) == k) { 0.0 } else { 1.0 }).collect();
			m.put_whole_mask(l);
		}
		let n = (0..m.shape.faces() as u32).filter(|f| m.shape.set_of(*f) == k).count();
		if n == 0 && a.op != SetOp::Shrink {
			bail!("there is no face set {k}");
		}
		Ok(json!({ "faces": n }))
	})
}
/// Hide faces, and what belongs to hidden faces only.
pub fn hide_faces(m: &mut Mesh, h: Vec<u8>) {
	for n in [attr::HIDE_FACE, attr::HIDE_VERT, attr::HIDE_EDGE] {
		m.attrs.remove(n);
	}
	if h.iter().all(|x| *x == 0) {
		return;
	}
	let (mut v, mut e) = (vec![2u8; m.verts()], vec![2u8; m.edges.len()]);
	for f in 0..m.faces() {
		for c in m.face_range(f) {
			for x in [&mut v[m.corner_verts[c] as usize], &mut e[m.corner_edges[c] as usize]] {
				*x = if *x == 2 { h[f] } else { *x & h[f] };
			}
		}
	}
	let tidy = |l: Vec<u8>| AttrData::Bool(l.into_iter().map(|x| (x == 1) as u8).collect());
	m.set_attr(attr::HIDE_VERT, Domain::Vertex, tidy(v));
	m.set_attr(attr::HIDE_EDGE, Domain::Edge, tidy(e));
	m.set_attr(attr::HIDE_FACE, Domain::Face, AttrData::Bool(h.into()));
}
/// From the faces that are sculpted to the ones the document has.
fn store_hidden(s: &mut Session, object: &str, h: Vec<u8>) -> Result<Json> {
	let (o, id) = target(s, object)?;
	let m = s.doc.meshes.get(id).unwrap();
	let h = match super::goal(s.doc.objects.get(o).unwrap(), m) {
		Goal::Level(n) => {
			let mut l = vec![1u8; m.faces()];
			multires::origins(m, n).iter().zip(&h).for_each(|(f, x)| l[*f as usize] &= *x);
			l
		}
		_ => h,
	};
	let n = h.iter().filter(|x| **x != 0).count();
	if n == h.len() {
		bail!("this would hide everything");
	}
	hide_faces(s.doc.meshes.get_mut(id).unwrap(), h);
	Ok(json!({ "hidden": n }))
}
pub fn hide(s: &mut Session, a: Hiding) -> Result<Json> {
	let (o, id) = target(s, &a.object)?;
	let m = Sculpt::open(s, o, id)?;
	let sh = &m.shape;
	let masked = |f: u32| sh.face(f).iter().map(|v| sh.mask_at(*v)).sum::<f32>() > 0.5 * sh.face(f).len() as f32;
	let h: Vec<u8> = (0..sh.faces() as u32)
		.into_par_iter()
		.with_min_len(4096)
		.map(|f| {
			let was = sh.is_hidden(f);
			(match a.what {
				Hide::Set => was || sh.set_of(f) == a.face_set,
				Hide::Others => sh.set_of(f) != a.face_set,
				Hide::Masked => was || masked(f),
				Hide::Unmasked => was || !masked(f),
				Hide::Invert => !was,
				Hide::Nothing => false,
			}) as u8
		})
		.collect();
	m.close(s);
	store_hidden(s, &a.object, h)
}

/// The view an outline was drawn in.
struct View {
	eye: Option<Vec3>,
	x: Vec3,
	y: Vec3,
	z: Vec3,
}
impl View {
	fn new(eye: Option<[f32; 3]>, sight: Option<[f32; 3]>, p: &[Vec3]) -> Result<View> {
		let mid = p.iter().sum::<Vec3>() / p.len().max(1) as f32;
		let z = match (eye, sight) {
			(Some(e), _) => mid - Vec3::from(e),
			(None, Some(d)) => d.into(),
			_ => bail!("say where one looks from: `eye`, or `sight` for the direction"),
		};
		let Some(z) = z.try_normalize() else { bail!("the direction of sight has no length") };
		let x = z.any_orthonormal_vector();
		Ok(View { eye: eye.map(Into::into), x, y: z.cross(x), z })
	}
	fn turned(&self, m: Mat3) -> View {
		View { eye: self.eye.map(|e| m * e), x: m * self.x, y: m * self.y, z: m * self.z }
	}
	/// Place on the screen; None behind the eye.
	fn flat(&self, p: Vec3) -> Option<Vec2> {
		match self.eye {
			None => Some(Vec2::new(p.dot(self.x), p.dot(self.y))),
			Some(e) => {
				let d = p - e;
				let w = d.dot(self.z);
				(w > 1e-9).then(|| Vec2::new(d.dot(self.x), d.dot(self.y)) / w)
			}
		}
	}
	/// The place at a depth behind a point of the screen.
	fn deep(&self, q: Vec2, t: f32) -> Vec3 {
		match self.eye {
			None => self.x * q.x + self.y * q.y + self.z * t,
			Some(e) => e + (self.x * q.x + self.y * q.y + self.z) * t,
		}
	}
	fn depth(&self, p: Vec3) -> f32 {
		(p - self.eye.unwrap_or_default()).dot(self.z)
	}
	fn towards(&self, p: Vec3) -> Vec3 {
		self.eye.map_or(-self.z, |e| (e - p).normalize_or_zero())
	}
}
fn inside(l: &[Vec2], q: Vec2) -> bool {
	let mut on = false;
	for i in 0..l.len() {
		let (a, b) = (l[i], l[(i + 1) % l.len()]);
		if (a.y > q.y) != (b.y > q.y) && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x {
			on = !on;
		}
	}
	on
}
/// Everything to the right of a line, as far as the object goes.
fn beyond(a: Vec2, b: Vec2, all: impl Iterator<Item = Vec2>) -> Option<Vec<Vec2>> {
	let d = (b - a).try_normalize()?;
	// x, y and the direction of sight are a right-handed system: y goes down as one sees it
	let n = Vec2::new(-d.y, d.x);
	let (mut lo, mut hi, mut far) = (0.0f32, a.distance(b), 0.0f32);
	for q in all {
		let e = q - a;
		(lo, hi, far) = (lo.min(e.dot(d)), hi.max(e.dot(d)), far.max(e.dot(n)));
	}
	let m = (hi - lo + far) * 0.1 + 1e-4;
	Some(vec![a + d * (lo - m), a + d * (hi + m), a + d * (hi + m) + n * (far + m), a + d * (lo - m) + n * (far + m)])
}
pub fn gesture(s: &mut Session, a: Gesture) -> Result<Json> {
	let (o, id) = target(s, &a.object)?;
	let p: Vec<Vec3> = a.points.iter().map(|p| Vec3::from(*p)).collect();
	if p.len() < if a.outline == Outline::Line { 2 } else { 3 } {
		bail!("a line needs two `points`, a polygon three");
	}
	let view = View::new(a.eye, a.sight, &p)?;
	let w = Sculpt::open(s, o, id)?;
	let sh = &w.shape;
	let corner = |k: u32| { let (lo, hi) = sh.bounds(); Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z }) };
	let mut flat_p: Vec<Vec2> = p.iter().filter_map(|p| view.flat(*p)).collect();
	if flat_p.len() < p.len() {
		bail!("some of the points lie behind the eye");
	}
	if a.outline == Outline::Line || a.what == Shaped::Project {
		if flat_p.len() < 2 {
			bail!("a line needs two `points`");
		}
		let mirrored = copies(a.mirror, [1; 3]);
		let all = (0..8).flat_map(|k| mirrored.iter().map(move |m| *m * corner(k))).filter_map(|c| view.flat(c)).collect::<Vec<_>>();
		match beyond(flat_p[0], flat_p[1], all.into_iter()) {
			Some(l) => flat_p = l,
			None => bail!("the line has no length"),
		}
	}
	let views: Vec<View> = copies(a.mirror, [1; 3]).iter().map(|m| view.turned(*m)).collect();
	if matches!(a.what, Shaped::Trim | Shaped::Keep | Shaped::Add) {
		if !matches!(w.goal, Goal::Base) {
			bail!("cutting needs a plain mesh: apply shape keys and levels first");
		}
		let cutters = views.iter().map(|v| prism(sh, v, &flat_p)).collect::<Result<Vec<_>>>()?;
		w.close(s);
		let m = s.doc.meshes.get(id).unwrap().clone();
		if !m.shape_keys.is_empty() {
			bail!("cutting cannot keep shape keys: apply or remove them first");
		}
		let op = match a.what {
			Shaped::Trim => Op::Difference,
			Shaped::Keep => Op::Intersect,
			_ => Op::Union,
		};
		let mut r = boolean(&m, &cutters, op, &boolean::Options { exact: false, fast: false, own: false })?;
		if r.faces() == 0 {
			bail!("nothing would be left");
		}
		r.attrs.remove(boolean::CUT);
		r.multires = Default::default();
		let n = r.faces();
		*s.doc.meshes.get_mut(id).unwrap() = r;
		return Ok(json!({ "faces": n }));
	}
	let hit = |q: Vec3, n: Vec3| views.iter().any(|v| (!a.front || n.dot(v.towards(q)) > 0.0) && v.flat(q).is_some_and(|q| inside(&flat_p, q)));
	match a.what {
		Shaped::Hide | Shaped::ShowOnly => {
			let h: Vec<u8> = (0..sh.faces() as u32).into_par_iter().with_min_len(2048).map(|f| { let on = hit(sh.center(f), sh.face_cross(f)); (sh.is_hidden(f) || on == (a.what == Shaped::Hide)) as u8 }).collect();
			w.close(s);
			return store_hidden(s, &a.object, h);
		}
		_ => w.close(s),
	}
	work(s, &a.object, |m| {
		let leaves = all_leaves(&m.shape);
		m.need_mask();
		let sh = &m.shape;
		Ok(match a.what {
			Shaped::Mask | Shaped::Unmask => {
				let to = if a.what == Shaped::Mask { a.strength.clamp(0.0, 1.0) } else { 0.0 };
				let l = sh.each(&leaves, |v| (!sh.vert_hidden(v) && sh.mask[v as usize] != to && hit(sh.pos[v as usize], sh.nrm[v as usize])).then_some(to));
				m.put_mask(&l);
				json!({ "vertices": l.len() })
			}
			Shaped::FaceSet => {
				let l: Vec<u32> = (0..sh.faces() as u32).into_par_iter().with_min_len(2048).filter(|&f| !sh.is_hidden(f) && hit(sh.center(f), sh.face_cross(f))).collect();
				if l.is_empty() {
					bail!("no face lies inside");
				}
				let k = m.new_set();
				m.set_faces(&l, k);
				json!({ "face_set": k, "faces": l.len() })
			}
			_ => {
				// onto the plane through the line and the eye
				let planes: Vec<(Vec3, Vec3)> = views.iter().map(|v| { let (p, q, r) = (v.deep(flat_p[0], 1.0), v.deep(flat_p[1], 1.0), v.deep(flat_p[0], 2.0)); let n = (q - p).cross(r - p).normalize_or_zero(); let far = v.deep(flat_p[2], 1.0) - p; (p, if n.dot(far) < 0.0 { -n } else { n }) }).collect();
				m.shape.keep(&leaves);
				let sh = &m.shape;
				let l = sh.each(&leaves, |v| {
					let free = 1.0 - sh.mask_at(v);
					let q = sh.pos[v as usize];
					if free <= 0.0 || sh.vert_hidden(v) || !hit(q, sh.nrm[v as usize]) {
						return None;
					}
					let to = planes.iter().zip(&views).fold(q, |q, ((p, n), v)| if v.flat(q).is_some_and(|x| inside(&flat_p, x)) { q - *n * (q - *p).dot(*n).max(0.0) } else { q });
					Some(q.lerp(to, free * a.strength.clamp(0.0, 1.0)))
				});
				m.put(&l);
				json!({ "vertices": l.len() })
			}
		})
	})
}
/// The outline as a solid that goes through the whole object.
fn prism(sh: &Shape, v: &View, l: &[Vec2]) -> Result<Mesh> {
	let (lo, hi) = sh.bounds();
	let d: Vec<f32> = (0..8).map(|k| v.depth(Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z }))).collect();
	let (near, far) = d.iter().fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
	let m = (far - near) * 0.1 + 1e-4;
	let near = if v.eye.is_some() { (near - m).max((far - near).max(far) * 1e-3) } else { near - m };
	// points close together make slivers
	let size = l.iter().map(|p| p.distance(l[0])).fold(0.0, f32::max);
	let mut q: Vec<Vec2> = Vec::new();
	for p in l {
		if q.last().is_none_or(|x| x.distance(*p) > size * 1e-3) && q.first().is_none_or(|x| x.distance(*p) > size * 1e-3) {
			q.push(*p);
		}
	}
	let area: f32 = (0..q.len()).map(|i| q[i].perp_dot(q[(i + 1) % q.len()])).sum();
	if q.len() < 3 || area.abs() < size * size * 1e-6 {
		bail!("the outline encloses nothing");
	}
	if area < 0.0 {
		q.reverse();
	}
	let n = q.len() as u32;
	let p: Vec<Vec3> = q.iter().map(|q| v.deep(*q, near)).chain(q.iter().map(|q| v.deep(*q, far + m))).collect();
	let mut f: Vec<Vec<u32>> = vec![(0..n).rev().collect(), (n..2 * n).collect()];
	f.extend((0..n).map(|i| { let j = (i + 1) % n; vec![i, j, j + n, i + n] }));
	let mut out = Mesh::from_faces("Cutter", p, &f);
	let t = out.tris().0;
	let volume: f32 = t.iter().map(|t| { let [a, b, c] = t.map(|c| out.positions[out.corner_verts[c as usize] as usize] - out.positions[0]); a.dot(b.cross(c)) }).sum();
	if volume < 0.0 {
		r3d_core::commands::flip_faces(&mut out);
	}
	Ok(out)
}
pub fn extract(s: &mut Session, a: Extracting) -> Result<Json> {
	let (o, id) = target(s, &a.object)?;
	let w = Sculpt::open(s, o, id)?;
	let sh = &w.shape;
	let l: Vec<u32> = (0..sh.faces() as u32)
		.filter(|&f| {
			!sh.is_hidden(f) && match a.from {
				Extract::Mask => sh.face(f).iter().map(|v| sh.mask_at(*v)).sum::<f32>() > a.threshold * sh.face(f).len() as f32,
				Extract::Set => sh.set_of(f) == a.face_set,
			}
		})
		.collect();
	let src = match &w.fine {
		Some(f) => Mesh { positions: sh.pos.clone().into(), ..f.mesh.clone() },
		None => { let m = s.doc.meshes.get(id).unwrap(); Mesh { positions: sh.pos.clone().into(), shape_keys: Vec::new(), ..m.clone() } }
	};
	w.close(s);
	if l.is_empty() {
		bail!("{}", if a.from == Extract::Mask { "nothing is masked" } else { "there is no such face set" });
	}
	let mut m = flat::part(&src, &l, &[], &[]);
	for n in [attr::MASK, attr::FACE_SET, attr::HIDE_FACE, attr::HIDE_VERT, attr::HIDE_EDGE] {
		m.attrs.remove(n);
	}
	m.multires = Default::default();
	m.anim = Default::default();
	m.name = if a.name.is_empty() { format!("{} Extract", s.doc.objects.get(o).unwrap().name) } else { a.name.clone() };
	// the border runs along the edges of faces: draw it straight
	let small = Shape::new(&m, &m.positions);
	for _ in 0..a.smooth.min(100) {
		let p = m.positions.make_mut();
		let l: Vec<(usize, Vec3)> = (0..p.len()).filter(|v| small.border[*v]).map(|v| (v, brush::mean(&small, v as u32, |u| p[u as usize]).lerp(p[v], 0.5))).collect();
		l.into_iter().for_each(|(v, q)| p[v] = q);
	}
	let name = m.name.clone();
	let new = edit::sibling(s, o, m);
	let ob = s.doc.objects.get_mut(new).unwrap();
	ob.modifiers.clear();
	ob.selected = false;
	let name = s.doc.objects.rename(new, &name).unwrap_or(name);
	if a.thickness > 0.0 {
		s.quiet("modifier.add", json!({ "object": name, "kind": "solidify", "params": { "thickness": a.thickness, "offset": 1.0 } }))?;
	}
	Ok(json!({ "object": name, "faces": l.len() }))
}
/// A new mesh of even squares. Mask, face sets, colours and weights are taken from the nearest place of the old one.
pub fn remeshed(m: &Mesh, step: f32, project: bool, adaptivity: f32) -> Result<Mesh> {
	let mut out = remesh::remesh(m, step, Place::Mean, 0.0)?;
	if adaptivity > 0.0 {
		out = remesh::adapt(&out, step, adaptivity);
	}
	let (t, corners, faces) = Tris::of(m);
	if project {
		let p: Vec<Vec3> = out.positions.par_iter().with_min_len(1024).map(|p| t.nearest(*p, step * 1.5).map_or(*p, |h| h.point)).collect();
		out.positions = p.into();
		// squares that were folded by it get their peace back
		let sh = Shape::new(&out, &out.positions);
		let l: Vec<Vec3> = (0..sh.verts() as u32).into_par_iter().with_min_len(1024).map(|v| {
			let q = sh.pos[v as usize];
			let d = brush::mean(&sh, v, |u| sh.pos[u as usize]) - q;
			q + (d - sh.nrm[v as usize] * d.dot(sh.nrm[v as usize])) * 0.5
		}).collect();
		out.positions = l.into();
	}
	let near = |p: Vec3| t.nearest(p, f32::MAX);
	let verts: Vec<_> = out.positions.par_iter().with_min_len(1024).map(|p| near(*p)).collect();
	for (n, a) in &m.attrs {
		if n.starts_with(".select") || n.starts_with(".hide") {
			continue;
		}
		match (a.domain, &a.data) {
			(Domain::Vertex | Domain::Corner, AttrData::F32(_) | AttrData::Vec3(_) | AttrData::Vec4(_)) if n != attr::NORMAL => {
				let l: Vec<glam::Vec4> = verts
					.par_iter()
					.with_min_len(4096)
					.map(|h| {
						let Some(h) = h else { return glam::Vec4::ZERO };
						let c = corners[h.tri as usize];
						(0..3).map(|i| a.data.get4(if a.domain == Domain::Vertex { m.corner_verts[c[i] as usize] } else { c[i] } as usize) * h.w[i]).sum()
					})
					.collect();
				let data = match &a.data {
					AttrData::F32(_) => AttrData::F32(l.iter().map(|x| x.x).collect()),
					AttrData::Vec3(_) => AttrData::Vec3(l.iter().map(|x| x.truncate()).collect()),
					_ => AttrData::Vec4(l.into()),
				};
				out.attrs.insert(n.clone(), Attribute { domain: Domain::Vertex, data });
			}
			(Domain::Face, AttrData::I32(b)) if n == attr::FACE_SET => {
				let l: Vec<i32> = (0..out.faces()).into_par_iter().with_min_len(1024).map(|f| near(out.face_verts(f).iter().map(|v| out.positions[*v as usize]).sum::<Vec3>() / out.face_verts(f).len() as f32).map_or(1, |h| b[faces[h.tri as usize] as usize])).collect();
				out.set_attr(n, Domain::Face, AttrData::I32(l.into()));
			}
			_ => {}
		}
	}
	if m.bools(attr::SHARP_FACE).is_some_and(|b| b.first() == Some(&1)) {
		out.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1; out.faces()].into()));
	}
	(out.active_color, out.active_group, out.props, out.anim) = (m.active_color.clone(), m.active_group.clone(), m.props.clone(), m.anim.clone());
	Ok(out)
}
pub fn remesh_all(s: &mut Session, a: Remesh) -> Result<Json> {
	let (o, id) = target(s, &a.object)?;
	let w = Sculpt::open(s, o, id)?;
	// the shape that is sculpted, whatever level or key that is
	let m = match &w.fine {
		Some(f) => Mesh { positions: w.shape.pos.clone().into(), ..f.mesh.clone() },
		None => Mesh { positions: w.shape.pos.clone().into(), ..s.doc.meshes.get(id).unwrap().clone() },
	};
	let step = if a.voxel > 0.0 { a.voxel } else { w.shape.size() * 0.01 };
	w.close(s);
	let r = remeshed(&m, step, a.project, a.adaptivity)?;
	let n = r.faces();
	*s.doc.meshes.get_mut(id).unwrap() = Mesh { name: m.name.clone(), ..r };
	s.doc.objects.get_mut(o).unwrap().modifiers.retain(|m| m.kind != multires::KIND);
	Ok(json!({ "faces": n, "voxel": step }))
}
/// Triangles, as dynamic topology wants them.
pub fn triangles(s: &mut Session, id: Id<Mesh>) {
	let Some(m) = s.doc.meshes.get(id) else { return };
	if m.corners() != 3 * m.faces() {
		let t = generate::triangulate(m, "beauty", "beauty", 4, false);
		let m = s.doc.meshes.get_mut(id).unwrap();
		*m = Mesh { multires: Default::default(), ..t };
	}
}
pub fn detail(s: &mut Session, a: Detail) -> Result<Json> {
	let (_, id) = target(s, &a.object)?;
	if a.detail <= 0.0 {
		bail!("`detail` is the length of the edges: more than 0");
	}
	let area: f32 = { let m = s.doc.meshes.get(id).unwrap(); m.tris().0.iter().map(|t| { let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize]); (b - a).cross(c - a).length() * 0.5 }).sum() };
	if area / (a.detail * a.detail * 0.43) > 2e7 {
		bail!("this would make more than 20 million triangles; take longer edges");
	}
	triangles(s, id);
	let doc = s.doc.clone();
	work(s, &a.object, |m| {
		m.make_dynamic(&doc)?;
		let (lo, hi) = m.shape.bounds();
		m.refine(&[(lo + hi) * 0.5], (hi - lo).length(), a.detail, a.refine);
		Ok(json!({ "triangles": m.shape.faces() }))
	})
}
/// Object whose mesh is sculpted, for the parts of the interface that need its numbers.
pub fn set_under(s: &mut Session, object: Id<Object>, face: u32) -> i32 {
	let Some(id) = s.doc.objects.get(object).and_then(|o| o.data_id::<Mesh>()) else { return 1 };
	s.doc.meshes.get(id).and_then(|m| m.ints(attr::FACE_SET)).and_then(|l| l.get(face as usize).copied()).unwrap_or(1)
}

pub fn register(r: &mut Registry) {
	use super::{in_sculpt_mode as sculpting, on_mesh};
	use r3d_core::Drag;
	r.add::<Filter, _, _>("sculpt.filter", "Mesh Filter", "Smooth, inflate, relax, sharpen, roughen, scale or round the whole mesh; masked and hidden parts stay.", filter).menu("Sculpt").drag(Drag::Factor("strength")).poll(on_mesh);
	r.add::<MaskAll, _, _>("sculpt.mask", "Edit Mask", "Fill, clear, invert, blur, sharpen, grow or shrink the mask.", mask).poll(on_mesh);
	r.add::<Cavity, _, _>("sculpt.mask_from_cavity", "Mask from Cavity", "Mask the valleys of the surface, or its ridges.", cavity).menu("Mask").poll(on_mesh);
	r.add::<Sets, _, _>("sculpt.face_sets", "Face Sets From", "Divide the faces into sets: the masked part, loose pieces, materials, angles, seams, sharp edges.", sets).poll(on_mesh);
	r.add::<SetEdit, _, _>("sculpt.face_set_edit", "Edit Face Set", "Grow or shrink a face set, or mask everything else.", edit_set).poll(on_mesh);
	r.add::<Hiding, _, _>("sculpt.hide", "Hide", "Hide a face set, everything else, the masked or the free part; or show everything.", hide).poll(on_mesh);
	r.add::<Gesture, _, _>("sculpt.gesture", "Shape on the View", "Mask, hide, cut off, add or flatten what lies inside an outline as one sees it.", gesture).poll(on_mesh);
	r.add::<Extracting, _, _>("sculpt.extract", "Extract", "Make a new object of the masked part or of a face set, with a thickness.", extract).menu("Mask").poll(on_mesh);
	r.add::<Remesh, _, _>("sculpt.remesh", "Voxel Remesh", "A new mesh of even squares in the same shape. Mask, face sets, colours and weights are kept.", remesh_all).keys(&["sculpt:Ctrl+R"]).menu("Sculpt").poll(on_mesh);
	r.add::<Detail, _, _>("sculpt.detail", "Flood Detail", "Give all triangles edges of one length.", detail).menu("Sculpt").poll(on_mesh);
	// the usual keys
	r.add::<r3d_core::NoParams, _, _>("sculpt.mask_clear", "Clear Mask", "Nothing is protected any more.", |s, _| mask(s, MaskAll { op: MaskOp::Clear, ..Default::default() })).keys(&["sculpt:Alt+M"]).menu("Mask").poll(sculpting);
	r.add::<r3d_core::NoParams, _, _>("sculpt.mask_invert", "Invert Mask", "Free what is protected and the other way round.", |s, _| mask(s, MaskAll { op: MaskOp::Invert, ..Default::default() })).keys(&["sculpt:Ctrl+I"]).menu("Mask").poll(sculpting);
	r.add::<r3d_core::NoParams, _, _>("sculpt.show_all", "Show All", "Nothing is hidden any more.", |s, _| hide(s, Hiding { what: Hide::Nothing, ..Default::default() })).keys(&["sculpt:Alt+H"]).menu("Face Sets").poll(sculpting);
}
