//! Sculpting brushes. A dab reads the surface as it is, works out on all cores how far every vertex under it goes, and
//! moves them afterwards: mirrored dabs that overlap see the same surface, so the two sides stay equal.
use super::Sculpt;
use super::anchored::{Boundary, Pose};
use super::cloth::Cloth;
use super::masks;
use crate::aim::{Aim, Axes, Dab, Usual};
use crate::shape::{Hit, Shape};
use crate::stroke::{Falloff, Method, Place, Way};
use anyhow::{Result, bail};
use glam::{Mat3, Vec2, Vec3};
use r3d_core::Document;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

macro_rules! kinds {
	($($k:ident $id:literal $label:literal $doc:literal, $s:literal $f:ident $sp:literal $front:literal;)*) => {
		#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
		#[serde(rename_all = "snake_case")]
		pub enum Brush {
			#[default]
			$(#[doc = $doc] $k,)*
		}
		/// id, name, what it does, and the settings it starts with
		pub const BRUSHES: &[Preset] = &[$(Preset { brush: Brush::$k, id: $id, label: $label, doc: $doc, strength: $s, falloff: Falloff::$f, spacing: $sp, front: $front }),*];
	};
}
#[derive(Clone, Copy, Debug)]
pub struct Preset {
	pub brush: Brush,
	pub id: &'static str,
	pub label: &'static str,
	pub doc: &'static str,
	pub strength: f32,
	pub falloff: Falloff,
	pub spacing: f32,
	pub front: bool,
}
kinds! {
	Draw "draw" "Draw" "Raises the surface, or lowers it", 0.5 Smooth 0.1 true;
	DrawSharp "draw_sharp" "Draw Sharp" "Cuts fine lines and creases", 0.5 Sharp 0.05 true;
	Clay "clay" "Clay" "Fills up to a plane a little above the surface", 0.5 Sphere 0.05 true;
	ClayStrips "clay_strips" "Clay Strips" "Lays down flat bands with a square tip", 0.5 Smooth 0.05 true;
	Layer "layer" "Layer" "Raises everything to the same height", 0.5 Smooth 0.1 true;
	Inflate "inflate" "Inflate" "Pushes every vertex along its own normal", 0.5 Smooth 0.1 false;
	Blob "blob" "Blob" "Swells the surface to a ball", 0.5 Smooth 0.1 false;
	Crease "crease" "Crease" "Cuts a groove and draws its sides together", 0.25 Sharp 0.1 true;
	Smooth "smooth" "Smooth" "Evens out bumps", 0.5 Smooth 0.1 false;
	Relax "relax" "Relax" "Spreads the vertices evenly without changing the shape", 0.5 Smooth 0.1 false;
	Flatten "flatten" "Flatten" "Presses the surface to a plane from both sides", 0.5 Smooth 0.1 true;
	Fill "fill" "Fill" "Raises valleys to the plane", 0.5 Smooth 0.1 true;
	Scrape "scrape" "Scrape" "Takes off what stands above the plane", 0.5 Smooth 0.1 true;
	MultiplaneScrape "multiplane_scrape" "Multi-plane Scrape" "Scrapes two planes that meet in an edge along the stroke", 0.7 Smooth 0.05 true;
	Pinch "pinch" "Pinch" "Draws the surface together to a line", 0.5 Smooth 0.1 false;
	Grab "grab" "Grab" "Takes hold of the surface and moves it", 1.0 Smooth 0.1 false;
	ElasticGrab "elastic_grab" "Elastic Grab" "Moves the surface as if it were rubber", 1.0 Smooth 0.1 false;
	SnakeHook "snake_hook" "Snake Hook" "Draws horns and strands out of the surface", 1.0 Smooth 0.05 false;
	Thumb "thumb" "Thumb" "Shoves the surface sideways, like a thumb on clay", 1.0 Smooth 0.1 false;
	Nudge "nudge" "Nudge" "Pushes the surface along the stroke", 0.5 Smooth 0.1 false;
	Rotate "rotate" "Rotate" "Turns the surface round the first point: move round it", 1.0 Smooth 0.1 false;
	Pose "pose" "Pose" "Bends a limb round the place where it joins the body", 1.0 Smooth 0.1 false;
	Boundary "boundary" "Boundary" "Bends, widens or moves the open edge of a mesh", 1.0 Smooth 0.1 false;
	Cloth "cloth" "Cloth" "Moves the surface as a piece of cloth", 0.5 Smooth 0.1 false;
	Mask "mask" "Mask" "Protects parts from all other brushes", 1.0 Smooth 0.1 false;
	FaceSets "face_sets" "Draw Face Sets" "Gives the faces under the brush a set of their own", 1.0 Constant 0.1 true;
	Density "density" "Density" "Only refines or thins out the triangles, with dynamic topology", 1.0 Constant 0.25 false;
}
impl Brush {
	pub fn preset(self) -> &'static Preset {
		BRUSHES.iter().find(|p| p.brush == self).unwrap()
	}
	/// Hold on to the surface where they began: later points are movement, not places on the surface.
	pub fn anchored(self) -> bool {
		use Brush::*;
		matches!(self, Grab | ElasticGrab | Thumb | Rotate | Pose | Boundary)
	}
	/// Follow the pointer through space.
	pub fn floats(self) -> bool {
		self.anchored() || self == Brush::SnakeHook || self == Brush::Cloth
	}
}

macro_rules! choice {
	($(#[$m:meta])* $n:ident $list:ident { $($k:ident $id:literal $label:literal),* $(,)? }) => {
		$(#[$m])*
		#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
		#[serde(rename_all = "snake_case")]
		pub enum $n { #[default] $($k),* }
		pub const $list: &[(&str, &str)] = &[$(($id, $label)),*];
	};
}
choice!(/// Which way a brush pushes
Toward TOWARDS { Normal "normal" "Area Normal", View "view" "View", X "x" "X", Y "y" "Y", Z "z" "Z" });
choice!(Elastic ELASTICS { Grab "grab" "Grab", GrabBiscale "grab_biscale" "Bi-Scale Grab", GrabTriscale "grab_triscale" "Tri-Scale Grab", Scale "scale" "Scale", Twist "twist" "Twist" });
choice!(PoseHow POSES { Rotate "rotate" "Rotate", Twist "twist" "Twist", Scale "scale" "Scale" });
choice!(BoundaryHow BOUNDARIES { Bend "bend" "Bend", Expand "expand" "Expand", Inflate "inflate" "Inflate", Grab "grab" "Grab", Twist "twist" "Twist", Smooth "smooth" "Smooth" });
choice!(ClothHow CLOTHS { Drag "drag" "Drag", Push "push" "Push", Pinch "pinch" "Pinch Point", Inflate "inflate" "Inflate", Grab "grab" "Grab", Expand "expand" "Expand" });
choice!(/// What dynamic topology does to edges under the brush
Refine REFINES { Both "both" "Subdivide and Collapse", Subdivide "subdivide" "Subdivide", Collapse "collapse" "Collapse" });

params! {
	/// A sculpting brush.
	#[derive(serde::Serialize, PartialEq)]
	pub struct Settings {
		brush: Brush,
		/// The other way: lower instead of raise, unmask instead of mask, magnify instead of pinch
		invert: bool,
		/// Several passes of one stroke add up. Without it a stroke that crosses itself stays as high as it is
		accumulate: Option<bool>,
		toward: Toward,
		/// Share of the radius the plane and the normal are taken from
		normal_radius: f32 = 0.5,
		/// Moves the plane of clay, flatten, fill and scrape up or down, as a share of the radius
		plane_offset: f32,
		/// Height of the layer brush in units of the object; 0 = by strength
		height: f32,
		/// How much crease, blob and snake hook draw together
		pinch: f32 = 0.5,
		/// How steep the two planes of multiplane_scrape fall away from the stroke, both together, in degrees
		angle: f32 = 60.0,
		/// 1 = round tip, 0 = square tip. Default: what suits the brush
		roundness: Option<f32>,
		/// Smooth a little after every dab
		auto_smooth: f32,
		/// For smooth: keep the volume and the larger shape (0 to 1)
		preserve: f32,
		elastic: Elastic,
		/// Elastic grab: 0 = volume may change, 0.5 = volume stays
		volume: f32 = 0.4,
		pose: PoseHow,
		/// Pose: joints the limb bends at
		segments: u32 = 1,
		/// Pose: how soft the joint is
		pose_smooth: u32 = 4,
		boundary: BoundaryHow,
		cloth: ClothHow,
		cloth_damping: f32 = 0.02,
		/// Mask: blur what is there instead of drawing
		mask_smooth: bool,
		/// Number of the face set to draw; 0 = a new one
		face_set: i32,
		/// Only the part of the mesh that hangs together with the first point
		auto_topology: bool,
		/// Only the face set of the first point
		auto_face_sets: bool,
		/// Leave open edges alone
		auto_border: bool,
		/// Leave the borders of face sets alone
		auto_set_border: bool,
		/// Rows of vertices over which auto_border and auto_set_border fade out
		auto_steps: u32 = 1,
		/// Only valleys (up to 1) or only ridges (down to -1)
		auto_cavity: f32,
		/// Dynamic topology: length of the edges the surface under the brush gets, in units of the object; 0 = off
		detail: f32,
		refine: Refine,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Stroke {
		/// Name of the object; empty = the active one
		object: String,
		#[serde(flatten)]
		tip: Settings,
		#[serde(flatten)]
		way: Way,
	}
}

/// What an anchored brush holds on to, per copy.
struct Anchor {
	first: Vec3,
	dabs: Vec<Dab>,
	leaves: Vec<u32>,
	pose: Vec<Pose>,
	edge: Vec<Boundary>,
	/// reference direction of a turn, and what was turned so far
	from: Option<Vec3>,
	angle: f32,
}

pub struct Running {
	pub set: Settings,
	pub aim: Aim,
	anchor: Option<Anchor>,
	cloth: Option<Cloth>,
	/// moved by strokes that do not add up
	lay: Vec<Vec3>,
	face_set: i32,
	/// last place of a brush that follows the pointer
	hook: Option<Vec3>,
	pub dabs: u32,
	began: bool,
	pressure: f32,
}

impl Running {
	pub fn new(doc: &Document, s: &mut Sculpt, set: &Settings, way: &Way) -> Result<Running> {
		let pre = set.brush.preset();
		if s.shape.faces() == 0 {
			bail!("the mesh has no faces");
		}
		let round = set.roundness.unwrap_or(if set.brush == Brush::ClayStrips { 0.25 } else { 1.0 });
		let aim = Aim::new(doc, way, s.shape.size(), Usual { strength: pre.strength, spacing: pre.spacing, falloff: pre.falloff, round })?;
		s.shape.begin();
		s.shape.auto = Vec::new();
		if set.detail > 0.0 {
			if way.method == Method::Anchored {
				bail!("dynamic topology does not go together with anchored dabs");
			}
			s.make_dynamic(doc)?;
		}
		if set.brush == Brush::Density && set.detail <= 0.0 {
			bail!("the density brush needs `detail`: the length of the edges");
		}
		Ok(Running { aim, anchor: None, cloth: None, lay: Vec::new(), face_set: set.face_set, hook: None, dabs: 0, began: false, pressure: 1.0, set: set.clone() })
	}
	/// The next point of the way.
	pub fn feed(&mut self, s: &mut Sculpt, p: Vec3, pressure: f32) {
		self.pressure = pressure;
		if self.set.brush.floats() {
			self.float(s, p, pressure);
			return;
		}
		let l = self.aim.path.feed(p, pressure);
		if self.aim.way.method == Method::Anchored {
			let (Some(a), Some(b)) = (self.aim.path.first, self.aim.path.end()) else { return };
			self.revert(s);
			let grown = a.distance(b);
			if grown > 0.0 {
				self.aim.r = grown;
				self.aim.spacing = 0.5;
				self.place(s, Place { p: a, pressure: 1.0, step: b - a, n: 0 });
			}
			return;
		}
		for d in l {
			self.place(s, d);
		}
	}
	pub fn finish(&mut self, s: &mut Sculpt) {
		for d in self.aim.path.finish() {
			self.place(s, d);
		}
		if let Some(c) = &mut self.cloth {
			c.settle(&mut s.shape);
		}
	}
	/// Everything back to where it was when the stroke began.
	fn revert(&mut self, s: &mut Sculpt) {
		let all: Vec<u32> = (0..s.shape.leaves.len() as u32).filter(|i| s.shape.is_kept(*i)).collect();
		let l = s.shape.each(&all, |v| Some(s.shape.old(v)).filter(|o| *o != s.shape.pos[v as usize]));
		s.put(&l);
		self.lay.iter_mut().for_each(|l| *l = Vec3::ZERO);
		s.restore_marks();
	}
	fn start(&mut self, s: &mut Sculpt, hit: &Hit) {
		if std::mem::replace(&mut self.began, true) {
			return;
		}
		let seeds: Vec<u32> = self.aim.copies.iter().map(|m| if m.abs_diff_eq(Mat3::IDENTITY, 1e-6) { hit.vert } else { s.shape.nearest(*m * hit.p, false).map_or(hit.vert, |h| h.vert) }).collect();
		s.shape.auto = masks::auto(&s.shape, &self.set, &seeds, hit.face);
		if self.set.brush == Brush::FaceSets && self.face_set == 0 {
			// the other way: carry on with the set the stroke began on
			self.face_set = if self.set.invert { s.shape.set_of(hit.face) } else { s.new_set() };
		}
		if self.aim.way.method == Method::Anchored {
			s.save_marks();
		}
	}
	/// Middle and normal of the surface under the brush.
	fn area(&self, s: &Shape, c: Vec3, r: f32, old: bool, near: &[u32]) -> (Vec3, Vec3) {
		let r = r * self.set.normal_radius.clamp(0.02, 2.0);
		let eye = self.aim.view(c);
		let side = |n: Vec3| eye.is_none_or(|e| n.dot(e) > 0.0);
		let part: Vec<[(Vec3, Vec3, f32); 2]> = near
			.par_iter()
			.map(|&i| {
				let mut l = [(Vec3::ZERO, Vec3::ZERO, 0.0); 2];
				for &v in &s.leaves[i as usize].verts {
					let (p, n) = if old { (s.old(v), s.old_normal(v)) } else { (s.pos[v as usize], s.nrm[v as usize]) };
					let d = p.distance_squared(c);
					if d < r * r {
						let w = 1.0 - d.sqrt() / r;
						let l = &mut l[!side(n) as usize];
						*l = (l.0 + p * w, l.1 + n * w, l.2 + w);
					}
				}
				l
			})
			.collect();
		let sum = part.iter().fold([(Vec3::ZERO, Vec3::ZERO, 0.0); 2], |a, b| [0, 1].map(|k| (a[k].0 + b[k].0, a[k].1 + b[k].1, a[k].2 + b[k].2)));
		let l = if sum[0].2 > 0.0 { sum[0] } else { sum[1] };
		if l.2 > 0.0 && l.1.length_squared() > 1e-12 {
			return (l.0 / l.2, l.1.normalize());
		}
		// a brush smaller than the faces
		match s.nearest(c, old) {
			Some(h) => (h.p, if old { s.old_normal(h.vert) } else { s.face_cross(h.face).normalize_or(Vec3::Z) }),
			None => (c, Vec3::Z),
		}
	}
	fn push_dir(&self, n: Vec3, c: Vec3) -> Vec3 {
		match self.set.toward {
			Toward::Normal => n,
			Toward::View => self.aim.view(c).unwrap_or(n),
			Toward::X => Vec3::X,
			Toward::Y => Vec3::Y,
			Toward::Z => Vec3::Z,
		}
	}
	/// Strokes that stay at their height when they cross themselves work on the surface as it was.
	pub fn layered(&self) -> bool {
		use Brush::*;
		match self.set.brush {
			Layer | DrawSharp => true,
			Draw | Inflate | Blob | Crease => !self.set.accumulate.unwrap_or(false) && self.set.detail <= 0.0,
			_ => false,
		}
	}

	/// One dab with all its copies.
	fn place(&mut self, s: &mut Sculpt, d: Place) {
		let layered = self.layered();
		let r = self.aim.radius(d.pressure);
		let p = self.aim.scatter(&d, r);
		let Some(hit) = self.aim.snap(&s.shape, p, layered) else { return };
		self.start(s, &hit);
		self.dabs += 1;
		let roll = self.aim.roll(d.n);
		if self.set.detail > 0.0 {
			let c: Vec<Vec3> = self.aim.copies.iter().map(|m| *m * hit.p).collect();
			s.refine(&c, r, self.set.detail, self.set.refine);
			if self.set.brush == Brush::Density {
				return;
			}
		}
		let mut leaves = Vec::new();
		let mut axes = Axes::default();
		let dabs: Vec<Dab> = self
			.aim
			.copies
			.iter()
			.map(|m| {
				let c = *m * hit.p;
				let mut near = Vec::new();
				s.shape.near(c, r, layered, &mut near);
				let (mid, n) = self.area(&s.shape, c, r, layered, &near);
				leaves.append(&mut near);
				let step = *m * d.step;
				Dab { c, n, mid, axes: axes.of(m, n, step), step, r, s: self.aim.amount(d.pressure), roll }
			})
			.collect();
		leaves.sort_unstable();
		leaves.dedup();
		if leaves.is_empty() {
			return;
		}
		self.dab(s, &dabs, &leaves);
	}
	pub(super) fn weight(&self, q: Vec3, n: Vec3, d: &Dab) -> f32 {
		self.aim.weight(q, || n, d)
	}
	pub(super) fn free(&self, s: &Shape, v: u32) -> f32 {
		let m = 1.0 - s.mask_at(v);
		let m = if s.vert_hidden(v) { 0.0 } else { m };
		if s.auto.is_empty() { m } else { m * s.auto[v as usize] }
	}
	/// Movement of all copies together: where they overlap, they share the work.
	fn mix(l: impl Iterator<Item = (f32, Vec3)>) -> Option<Vec3> {
		let (mut sum, mut all, mut most) = (Vec3::ZERO, 0.0, 0.0f32);
		for (w, d) in l {
			sum += d * w;
			all += w;
			most = most.max(w);
		}
		(all > 0.0).then(|| sum * (most / all))
	}

	fn dab(&mut self, s: &mut Sculpt, dabs: &[Dab], leaves: &[u32]) {
		use Brush::*;
		let b = self.set.brush;
		if b == Mask || b == FaceSets {
			return self.mark(s, dabs, leaves);
		}
		let sign = if self.set.invert { -1.0 } else { 1.0 };
		s.shape.keep(leaves);
		if self.layered() {
			self.lay.resize(s.shape.verts(), Vec3::ZERO);
			let (me, sh) = (&*self, &s.shape);
			let l = sh.each(leaves, |v| {
				let (q, n) = (sh.old(v), sh.old_normal(v));
				let free = me.free(sh, v);
				if free <= 0.0 {
					return None;
				}
				let d = Self::mix(dabs.iter().map(|d| {
					let w = me.weight(q, n, d);
					if w <= 0.0 {
						return (0.0, Vec3::ZERO);
					}
					let h = d.s * d.r * sign;
					let to = match b {
						Layer => n * if me.set.height > 0.0 { me.set.height * sign } else { h * 0.4 },
						Inflate => n * h * 0.5,
						Blob => (q - (d.c - d.n * d.r * 0.6)).normalize_or(d.n) * h * 0.6,
						Crease => -me.push_dir(d.n, d.c) * h * 0.8,
						DrawSharp => -me.push_dir(d.n, d.c) * h * 0.5,
						_ => me.push_dir(d.n, d.c) * h * 0.5,
					};
					(w, to)
				}))? * free;
				let has = me.lay[v as usize];
				// a layer has its height everywhere the brush was; nothing is taken back
				(d.length_squared() > has.length_squared()).then_some(d)
			});
			let mut to = Vec::with_capacity(l.len());
			for (v, d) in l {
				let has = std::mem::replace(&mut self.lay[v as usize], d);
				to.push((v, s.shape.pos[v as usize] + d - has));
			}
			s.put(&to);
			if b == Crease && self.set.pinch > 0.0 {
				self.press(s, dabs, leaves, Pinch, self.set.pinch);
			}
		} else if b == Smooth || b == Relax {
			let k = dabs[0].s * 4.0 * (self.aim.spacing / 0.1).clamp(0.1, 1.0);
			self.smooth(s, dabs, leaves, k, b == Relax);
			return;
		} else {
			self.press(s, dabs, leaves, b, 1.0);
		}
		if self.set.auto_smooth > 0.0 {
			self.smooth(s, dabs, leaves, self.set.auto_smooth * 2.0, false);
		}
	}
	/// Brushes whose dabs add up.
	fn press(&mut self, s: &mut Sculpt, dabs: &[Dab], leaves: &[u32], b: Brush, by: f32) {
		use Brush::*;
		let sign = if self.set.invert { -1.0 } else { 1.0 };
		let every = (self.aim.spacing / 0.1).clamp(0.02, 5.0);
		let (me, sh) = (&*self, &s.shape);
		let slope = (self.set.angle.clamp(0.0, 170.0) * 0.5).to_radians().tan();
		let l = sh.each(leaves, |v| {
			let q = sh.pos[v as usize];
			let free = me.free(sh, v);
			if free <= 0.0 {
				return None;
			}
			let d = Self::mix(dabs.iter().map(|d| {
				let w = me.weight(q, sh.nrm[v as usize], d);
				if w <= 0.0 {
					return (0.0, Vec3::ZERO);
				}
				// share of the way to the goal that one dab goes
				let part = 1.0 - (1.0 - (d.s * by).clamp(0.0, 1.0) * 0.5).powf(every);
				let rise = d.s * d.r * every * 0.1 * sign * by;
				let over = |up: f32| (q - d.mid).dot(d.n) - (up + me.set.plane_offset) * d.r;
				let to = match b {
					Draw | Layer => me.push_dir(d.n, d.c) * rise,
					Inflate => sh.nrm[v as usize] * rise,
					Blob => (q - (d.c - d.n * d.r * 0.6)).normalize_or(d.n) * rise,
					Crease | DrawSharp => -me.push_dir(d.n, d.c) * rise,
					Clay => d.n * -(over(0.12 * sign) * sign).min(0.0) * sign * part,
					ClayStrips => d.n * -(over(0.25 * sign * d.s.max(0.2)) * sign).min(0.0) * sign * part,
					Flatten => d.n * -over(0.0) * part * sign,
					Fill => d.n * -(over(0.0) * sign).min(0.0) * sign * part,
					Scrape => d.n * -(over(0.0) * sign).max(0.0) * sign * part,
					MultiplaneScrape => {
						let x = (q - d.c).dot(d.axes.0).abs();
						// two slopes that meet on the way of the brush
						let o = (q - d.c).dot(d.n) + x * slope * sign - me.set.plane_offset * d.r;
						d.n * -(o * sign).max(0.0) * sign * part
					}
					Pinch => {
						let e = d.c - q;
						let e = e - d.n * e.dot(d.n);
						// towards the line of the stroke, less along it
						let along = if d.step.length_squared() > 0.0 { d.axes.1 * e.dot(d.axes.1) * 0.75 } else { Vec3::ZERO };
						(e - along) * part * 0.5 * if b == me.set.brush { sign } else { 1.0 }
					}
					Nudge => (d.step - d.n * d.step.dot(d.n)) * d.s * 2.0 * sign,
					_ => Vec3::ZERO,
				};
				(w, to)
			}))?;
			(d != Vec3::ZERO).then(|| q + d * free)
		});
		s.put(&l);
	}
	/// Even out: `k` rounds, the last one in part.
	fn smooth(&mut self, s: &mut Sculpt, dabs: &[Dab], leaves: &[u32], k: f32, along: bool) {
		let keep = self.set.preserve.clamp(0.0, 1.0);
		let sharpen = self.set.invert && !along && self.set.brush == Brush::Smooth;
		for i in 0..(k.ceil() as u32).min(20) {
			let part = (k - i as f32).min(1.0);
			let (me, sh) = (&*self, &s.shape);
			let w = |v: u32| {
				let free = me.free(sh, v);
				if free <= 0.0 { 0.0 } else { dabs.iter().map(|d| me.weight(sh.pos[v as usize], sh.nrm[v as usize], d)).fold(0.0, f32::max) * free * part }
			};
			let l = if keep > 0.0 && !along {
				even_keeping(sh, leaves, keep, w)
			} else {
				sh.each(leaves, |v| {
					let w = w(v);
					(w > 0.0).then(|| {
						let q = sh.pos[v as usize];
						let mut d = mean(sh, v, |u| sh.pos[u as usize]) - q;
						if along {
							d -= sh.nrm[v as usize] * d.dot(sh.nrm[v as usize]);
						}
						if sharpen { q - d * w * 0.35 } else { q + d * w }
					})
				})
			};
			s.put(&l);
		}
	}
	/// Masks and face sets.
	fn mark(&mut self, s: &mut Sculpt, dabs: &[Dab], leaves: &[u32]) {
		let sign = if self.set.invert { -1.0 } else { 1.0 };
		let part = 1.0 - (1.0 - dabs[0].s.clamp(0.0, 1.0) * 0.6).powf((self.aim.spacing / 0.1).clamp(0.02, 5.0));
		if self.set.brush == Brush::FaceSets {
			let (me, sh, id) = (&*self, &s.shape, self.face_set);
			let l: Vec<u32> = leaves
				.par_iter()
				.flat_map_iter(|i| {
					sh.leaves[*i as usize].faces.iter().copied().filter(move |&f| {
						let c = sh.center(f);
						!sh.is_hidden(f) && sh.set_of(f) != id && dabs.iter().any(|d| me.weight(c, sh.face_cross(f).normalize_or_zero(), d) > 0.05) && me.free(sh, sh.face(f)[0]) > 0.5
					})
				})
				.collect();
			s.set_faces(&l, id);
			return;
		}
		s.need_mask();
		let (me, sh) = (&*self, &s.shape);
		let l = sh.each(leaves, |v| {
			let w = dabs.iter().map(|d| me.weight(sh.pos[v as usize], sh.nrm[v as usize], d)).fold(0.0, f32::max) * if sh.auto.is_empty() { 1.0 } else { sh.auto[v as usize] } * part;
			let m = sh.mask[v as usize];
			let to = if me.set.mask_smooth { m + (masks::mean_of(sh, v) - m) * w } else { m + (if sign > 0.0 { 1.0 } else { 0.0 } - m) * w };
			// so that a full mask is really full
			let to = if to > 0.997 { 1.0 } else if to < 0.003 { 0.0 } else { to };
			(to != m && w > 0.0).then_some(to)
		});
		s.put_mask(&l);
	}

	// ---- brushes that hold on to something
	fn float(&mut self, s: &mut Sculpt, p: Vec3, pressure: f32) {
		let b = self.set.brush;
		if b == Brush::SnakeHook {
			return self.snake(s, p, pressure);
		}
		if self.anchor.is_none() {
			let Some(hit) = self.aim.snap(&s.shape, p, true) else { return };
			self.start(s, &hit);
			let r = self.aim.radius(pressure);
			let mut leaves = Vec::new();
			let mut axes = Axes::default();
			let dabs: Vec<Dab> = self
				.aim
				.copies
				.iter()
				.map(|m| {
					let c = *m * hit.p;
					let mut near = Vec::new();
					s.shape.near(c, r, true, &mut near);
					let (mid, n) = self.area(&s.shape, c, r, true, &near);
					leaves.append(&mut near);
					Dab { c, n, mid, axes: axes.of(m, n, Vec3::ZERO), step: Vec3::ZERO, r, s: self.aim.strength, roll: Vec2::X }
				})
				.collect();
			let mut a = Anchor { first: p, dabs, leaves, pose: Vec::new(), edge: Vec::new(), from: None, angle: 0.0 };
			match b {
				Brush::Pose => {
					a.pose = a.dabs.iter().map(|d| Pose::new(&s.shape, d, &self.set)).collect();
					a.leaves = (0..s.shape.leaves.len() as u32).collect();
				}
				Brush::Boundary => {
					a.edge = a.dabs.iter().filter_map(|d| Boundary::new(&s.shape, d, &self.aim.profile)).collect();
					a.leaves = (0..s.shape.leaves.len() as u32).collect();
				}
				Brush::ElasticGrab => a.leaves = (0..s.shape.leaves.len() as u32).collect(),
				_ => {}
			}
			a.leaves.sort_unstable();
			a.leaves.dedup();
			s.shape.keep(&a.leaves);
			if b == Brush::Cloth {
				let fine = a.dabs.iter().map(|d| (d.c, d.r)).collect::<Vec<_>>();
				self.cloth = Some(Cloth::new(&s.shape, &fine, &|v| self.free(&s.shape, v), &self.set));
			}
			self.anchor = Some(a);
			self.dabs += 1;
			return;
		}
		let a = self.anchor.as_mut().unwrap();
		let delta = p - a.first;
		let axis = a.dabs[0].n;
		// the turn, for brushes that turn
		let flat = delta - axis * delta.dot(axis);
		if flat.length() > a.dabs[0].r * 0.12 {
			match a.from {
				None => a.from = Some(flat),
				Some(f) => {
					a.angle += f.cross(flat).dot(axis).atan2(f.dot(flat));
					a.from = Some(flat);
				}
			}
		}
		self.dabs += 1;
		if b == Brush::Cloth {
			let mut c = self.cloth.take().unwrap();
			let place = self.aim.path.feed(p, pressure);
			let a = self.anchor.as_ref().unwrap();
			for d in &place {
				let l: Vec<Dab> = a.dabs.iter().zip(&self.aim.copies).map(|(x, m)| Dab { c: x.c + *m * (d.p - a.first), step: *m * d.step, ..*x }).collect();
				let to = c.step(&s.shape, &l, &self.aim.profile, &self.set);
				s.put(&to);
			}
			self.cloth = Some(c);
			return;
		}
		let a = self.anchor.as_ref().unwrap();
		let (me, sh) = (&*self, &s.shape);
		let k = self.aim.strength * if self.set.invert && !matches!(b, Brush::Grab | Brush::Thumb | Brush::ElasticGrab) { -1.0 } else { 1.0 };
		let turn = a.angle * k;
		let moves: Vec<Vec3> = self.aim.copies.iter().map(|m| *m * delta).collect();
		// a mirror turns the other way round
		let hand: Vec<f32> = self.aim.copies.iter().map(|m| m.determinant().signum()).collect();
		let ready: Vec<super::anchored::Ready> = a.pose.iter().zip(&moves).zip(&hand).map(|((p, d), h)| p.ready(*d * self.aim.strength, turn * h, &self.set)).collect();
		let l = sh.each(&a.leaves, |v| {
			let q = sh.old(v);
			let free = me.free(sh, v);
			let to = if free <= 0.0 {
				q
			} else {
				match b {
					Brush::Pose => {
						let d = Self::mix(a.pose.iter().zip(&ready).map(|(p, r)| { let w = p.reach(v); (w, if w > 0.0 { p.moved(r, v, q) - q } else { Vec3::ZERO }) }));
						q + d.unwrap_or(Vec3::ZERO) * free
					}
					Brush::Boundary => {
						let d = Self::mix(a.edge.iter().enumerate().map(|(i, e)| { let w = e.weight(v); (w, if w > 0.0 { e.moved(sh, v, q, moves[i] * k, turn * hand[i], me.set.boundary) - q } else { Vec3::ZERO }) }));
						q + d.unwrap_or(Vec3::ZERO) * free
					}
					Brush::ElasticGrab => {
						let d: Vec3 = a.dabs.iter().enumerate().map(|(i, d)| kelvin(q - d.c, d.r, d.n, moves[i] * me.aim.strength, turn * hand[i], &me.set)).sum();
						q + d * free
					}
					_ => {
						let d = Self::mix(a.dabs.iter().enumerate().map(|(i, d)| {
							let w = me.weight(q, sh.old_normal(v), d);
							let to = match b {
								Brush::Thumb => (moves[i] - d.n * moves[i].dot(d.n)) * k,
								Brush::Rotate => glam::Quat::from_axis_angle(d.n, turn * hand[i] * w) * (q - d.c) + d.c - q,
								_ => moves[i] * k,
							};
							(w, if b == Brush::Rotate && w > 0.0 { to / w } else { to })
						}));
						q + d.unwrap_or(Vec3::ZERO) * free
					}
				}
			};
			(to != sh.pos[v as usize]).then_some(to)
		});
		s.put(&l);
		if b == Brush::Boundary && self.set.boundary == BoundaryHow::Smooth {
			let l = a.edge.iter().flat_map(|e| e.even(&s.shape, (delta.length() / a.dabs[0].r * 8.0).min(30.0), &|v| me.free(&s.shape, v))).collect::<Vec<_>>();
			s.put(&l);
		}
	}
	fn snake(&mut self, s: &mut Sculpt, p: Vec3, pressure: f32) {
		if self.hook.is_none() {
			let Some(hit) = self.aim.snap(&s.shape, p, false) else { return };
			self.start(s, &hit);
			// from here on the brush flies: only the movement of the pointer counts
			self.hook = Some(hit.p);
		}
		let from = self.aim.path.end();
		for d in self.aim.path.feed(p, pressure) {
			if from.is_none() && d.step == Vec3::ZERO {
				continue;
			}
			let c = self.hook.unwrap();
			let r = self.aim.radius(d.pressure);
			if self.set.detail > 0.0 {
				let at: Vec<Vec3> = self.aim.copies.iter().map(|m| *m * c).collect();
				s.refine(&at, r, self.set.detail, self.set.refine);
			}
			let mut leaves = Vec::new();
			let mut axes = Axes::default();
			let dabs: Vec<Dab> = self
				.aim
				.copies
				.iter()
				.map(|m| {
					let c = *m * c;
					s.shape.near(c, r, false, &mut leaves);
					let n = (*m * d.step).normalize_or(Vec3::Z);
					Dab { c, n, mid: c, axes: axes.of(m, n, Vec3::ZERO), step: *m * d.step, r, s: self.aim.amount(d.pressure), roll: Vec2::X }
				})
				.collect();
			leaves.sort_unstable();
			leaves.dedup();
			s.shape.keep(&leaves);
			let (me, sh) = (&*self, &s.shape);
			let l = sh.each(&leaves, |v| {
				let q = sh.pos[v as usize];
				let free = me.free(sh, v);
				if free <= 0.0 {
					return None;
				}
				let m = Self::mix(dabs.iter().map(|d| {
					let w = me.weight(q, sh.nrm[v as usize], d);
					let e = d.c - q;
					// what follows the hook keeps close to its line
					let slim = (e - d.n * e.dot(d.n)) * (me.set.pinch * 0.35 * (d.step.length() / d.r).min(1.0));
					(w, d.step * d.s + slim)
				}))?;
				Some(q + m * free)
			});
			s.put(&l);
			self.hook = Some(c + d.step * self.aim.amount(d.pressure));
			self.dabs += 1;
			if self.set.auto_smooth > 0.0 {
				self.smooth(s, &dabs, &leaves, self.set.auto_smooth * 2.0, false);
			}
		}
	}
}

/// Mean of the neighbours; an open edge is only drawn along itself.
#[inline]
pub fn mean(s: &Shape, v: u32, at: impl Fn(u32) -> Vec3) -> Vec3 {
	let (mut sum, mut n) = (Vec3::ZERO, 0);
	let mut add = |u: u32| {
		sum += at(u);
		n += 1;
	};
	if s.border[v as usize] {
		s.along_border(v, &mut add);
	} else {
		s.around(v, &mut add);
	}
	if n == 0 { at(v) } else { sum / n as f32 }
}
/// Smoothing that pushes back what it took away (Vollmer, Mencl & Mueller 1999), so the volume stays.
pub fn even_keeping(s: &Shape, leaves: &[u32], keep: f32, w: impl Fn(u32) -> f32 + Sync) -> Vec<(u32, Vec3)> {
	let l = s.each(leaves, |v| Some(w(v)).filter(|w| *w > 0.0).map(|w| {
		let q = s.pos[v as usize];
		let m = mean(s, v, |u| s.pos[u as usize]);
		(w, m, m - (s.old(v) * 0.1 + q * 0.9))
	}));
	// kept for the next dab: only what is written is cleaned again
	thread_local!(static BACK: std::cell::RefCell<Vec<Vec3>> = Default::default());
	let mut back = BACK.take();
	back.resize(s.verts().max(back.len()), Vec3::ZERO);
	l.iter().for_each(|(v, x)| back[*v as usize] = x.2);
	let out = l.par_iter().with_min_len(1024).map(|(v, (w, m, b))| {
		let q = s.pos[*v as usize];
		let p = *m - (*b * 0.5 + mean(s, *v, |u| back[u as usize]) * 0.5) * keep;
		(*v, q.lerp(p, *w))
	}).collect();
	l.iter().for_each(|(v, _)| back[*v as usize] = Vec3::ZERO);
	BACK.set(back);
	out
}
/// Regularised Kelvinlets (de Goes & James 2017): the exact answer of an endless elastic body to a pull on a ball.
fn kelvin(x: Vec3, r: f32, n: Vec3, pull: Vec3, turn: f32, set: &Settings) -> Vec3 {
	// a = 1; b follows from how much the volume resists
	let b = 1.0 / (4.0 * (1.0 - set.volume.clamp(0.0, 0.5)));
	let grab = |e: f32| {
		let k = (x.length_squared() + e * e).sqrt();
		let c = e / (1.5 - b);
		(pull * ((1.0 - b) / k + e * e / (2.0 * k * k * k)) + x * (b * x.dot(pull) / (k * k * k))) * c
	};
	let e = r * 0.6;
	let near = {
		let k = (x.length_squared() + e * e).sqrt();
		e * e * e / 2.5 * (1.0 / (k * k * k) + 1.5 * e * e / k.powi(5))
	};
	match set.elastic {
		Elastic::Grab => grab(e),
		// differences of balls of several sizes fade faster
		Elastic::GrabBiscale => {
			let f = 2.0;
			(grab(e) * f - grab(e * f)) / (f - 1.0)
		}
		Elastic::GrabTriscale => {
			let (e1, e2, e3) = (1.0f32, 1.7, 2.6);
			let w2 = -(e3 * e3 - e1 * e1) / (e3 * e3 - e2 * e2);
			let w3 = (e2 * e2 - e1 * e1) / (e3 * e3 - e2 * e2);
			// `grab` is scaled to move the middle by `pull`: undo that, so that the far parts cancel
			let sum = grab(e * e1) / e1 + grab(e * e2) * (w2 / e2) + grab(e * e3) * (w3 / e3);
			sum / (1.0 / e1 + w2 / e2 + w3 / e3)
		}
		Elastic::Scale => x * near * (pull.length() / r) * if set.invert { -1.0 } else { 1.0 },
		Elastic::Twist => n.cross(x) * near * turn,
	}
}
