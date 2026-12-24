//! A picture of the edit: which strips show at a moment, put together from the bottom to the top, row by row on all
//! cores. Nothing that is covered is looked at.
use super::cut::{Cut, cut};
use super::defs::{Of, Set, inputs, transition};
use super::grade::{self, Op};
use super::media::{self, Cache, Want};
use super::pic::{Picture, Pixels, Placed, Rows, byte4};
use super::tables::show;
use super::{sound, text};
use anyhow::{Result, anyhow, bail};
use parking_lot::Mutex;
use r3d_2d::raster::blend;
use r3d_2d::raster::effects::{self, Place};
use r3d_2d::raster::list::{Pix, Rect};
use r3d_core::glam::{DAffine2, DVec2, Vec2, Vec4, Vec4Swizzles};
use r3d_core::{BlendMode, Document, Id, Modifier, Object, Scene, Strip, StripFilter, StripFit};
use rayon::prelude::*;
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// A picture of a scene that a strip asks for.
pub struct Shot<'a> {
	pub doc: &'a Document,
	pub scene: Id<Scene>,
	/// frame of that scene
	pub time: f64,
	/// `Id::NONE` = the camera of the scene
	pub camera: Id<Object>,
	pub width: usize,
	pub height: usize,
	/// leave out the world
	pub transparent: bool,
	/// for looking at while somebody works, not for a film
	pub quick: bool,
}
/// What making a picture needs from outside.
pub struct Ctx<'a> {
	/// folder of the project, for files whose path begins with `//`
	pub base: Option<&'a Path>,
	/// renders scenes
	pub scene: &'a mut dyn FnMut(&Shot) -> Result<Picture>,
	/// work with the small copies of films
	pub draft: bool,
	/// keep what is transparent; otherwise it is black
	pub transparent: bool,
	/// numbers with a point, for files of more than 8 bits
	pub deep: bool,
	/// scenes may be rendered roughly
	pub quick: bool,
	/// what could not be shown, with the names of the strips
	pub problems: Vec<String>,
}
impl<'a> Ctx<'a> {
	pub fn new(base: Option<&'a Path>, scene: &'a mut dyn FnMut(&Shot) -> Result<Picture>) -> Ctx<'a> {
		Ctx { base, scene, draft: false, transparent: false, deep: false, quick: false, problems: Vec::new() }
	}
}
/// For edits without scenes.
pub fn no_scenes(_: &Shot) -> Result<Picture> {
	bail!("scenes are not rendered here")
}

/// What a thread keeps from row to row.
#[derive(Default)]
pub struct Bench {
	pub rows: Rows,
	spare: Vec<Vec<Vec4>>,
}
impl Bench {
	fn take(&mut self, n: usize) -> Vec<Vec4> {
		let mut v = self.spare.pop().unwrap_or_default();
		v.clear();
		v.resize(n, Vec4::ZERO);
		v
	}
}

enum Node {
	Clear,
	Color(Vec4),
	/// from, to, direction in the frame (0 to 1), round
	Gradient(Vec4, Vec4, DAffine2, bool),
	Pic(Box<Placed>),
	Stack(Vec<Layer>),
	Ops(Box<Node>, Vec<Op>),
	Two(Box<Node>, Box<Node>, Two),
	Fade(Box<Node>, f32),
}
enum Layer {
	Over(Node, f32, BlendMode),
	/// changes what is below
	Change(Vec<Op>, f32),
}
enum Two {
	Cross(f32),
	Light(f32),
	Dip(f32, Vec4),
	Wipe { t: f32, shape: u8, turn: Vec2, soft: f32, inward: bool, aspect: f32 },
	/// pixels the first and the second are moved by
	Push((i64, i64), (i64, i64)),
	Add(f32),
	Subtract(f32),
	Multiply(f32),
	Blend(f32, BlendMode),
}
impl Node {
	/// Nothing below can be seen.
	fn covers(&self) -> bool {
		match self {
			Node::Clear | Node::Fade(..) => false,
			Node::Color(c) => c.w >= 1.0,
			Node::Gradient(a, b, ..) => a.w >= 1.0 && b.w >= 1.0,
			Node::Pic(p) => p.covers,
			Node::Stack(l) => l.iter().any(|l| matches!(l, Layer::Over(n, o, BlendMode::Normal) if *o >= 1.0 && n.covers())) && !l.iter().any(|l| matches!(l, Layer::Change(o, _) if o.iter().any(Op::cuts))),
			Node::Ops(n, o) => n.covers() && !o.iter().any(Op::cuts),
			Node::Two(a, b, k) => match k {
				Two::Dip(_, c) => c.w >= 1.0 && a.covers() && b.covers(),
				Two::Cross(_) | Two::Light(_) | Two::Wipe { .. } | Two::Push(..) => a.covers() && b.covers(),
				_ => a.covers(),
			},
		}
	}
	fn row(&self, y: usize, h: usize, out: &mut [Vec4], b: &mut Bench) {
		let w = out.len();
		match self {
			Node::Clear => out.fill(Vec4::ZERO),
			Node::Color(c) => out.fill(*c),
			Node::Gradient(from, to, at, round) => {
				let mut p = at.transform_point2(DVec2::new(0.5, y as f64 + 0.5));
				for o in out {
					*o = from.lerp(*to, if *round { p.length() } else { p.x }.clamp(0.0, 1.0) as f32);
					p += at.matrix2.x_axis;
				}
			}
			Node::Pic(p) => _ = p.row(y, out, &mut b.rows),
			Node::Fade(n, k) => {
				n.row(y, h, out, b);
				out.iter_mut().for_each(|c| *c *= *k);
			}
			Node::Ops(n, l) => {
				n.row(y, h, out, b);
				l.iter().for_each(|o| o.run(y, out));
			}
			Node::Stack(l) => {
				// begin with the topmost one that hides the rest
				let from = l.iter().rposition(|l| matches!(l, Layer::Over(n, o, BlendMode::Normal) if *o >= 1.0 && n.covers())).unwrap_or(0);
				let mut fresh = true;
				let mut t = b.take(w);
				for l in &l[from..] {
					match l {
						Layer::Over(n, o, _) if fresh => {
							n.row(y, h, out, b);
							if *o < 1.0 {
								out.iter_mut().for_each(|c| *c *= *o);
							}
						}
						Layer::Over(n, o, m) => {
							n.row(y, h, &mut t, b);
							if *m == BlendMode::Normal {
								let o = *o;
								out.iter_mut().zip(&t).for_each(|(c, s)| *c = *s * o + *c * (1.0 - s.w * o));
							} else {
								out.iter_mut().zip(&t).for_each(|(c, s)| *c = blend::blend(*m, *c, *s * *o));
							}
						}
						Layer::Change(ops, k) => {
							if fresh {
								out.fill(Vec4::ZERO);
							} else if *k >= 1.0 {
								ops.iter().for_each(|o| o.run(y, out));
							} else {
								t.copy_from_slice(out);
								ops.iter().for_each(|o| o.run(y, out));
								out.iter_mut().zip(&t).for_each(|(c, a)| *c = *a + (*c - *a) * *k);
							}
						}
					}
					fresh = false;
				}
				if fresh {
					out.fill(Vec4::ZERO);
				}
				b.spare.push(t);
			}
			Node::Two(p, q, k) => {
				if let Two::Push(d, e) = k {
					out.fill(Vec4::ZERO);
					let mut t = b.take(w);
					for (n, d) in [(p, d), (q, e)] {
						let from = y as i64 - d.1;
						if from < 0 || from >= h as i64 || d.0.unsigned_abs() as usize >= w {
							continue;
						}
						n.row(from as usize, h, &mut t, b);
						let (a, c) = (d.0.max(0) as usize, (-d.0).max(0) as usize);
						out[a..w - c].iter_mut().zip(&t[c..]).for_each(|(o, s)| *o = blend::over(*o, *s));
					}
					b.spare.push(t);
					return;
				}
				// do not work on what is not seen
				match k {
					Two::Cross(t) | Two::Light(t) if *t <= 0.0 => return p.row(y, h, out, b),
					Two::Cross(t) | Two::Light(t) if *t >= 1.0 => return q.row(y, h, out, b),
					_ => {}
				}
				p.row(y, h, out, b);
				let mut v = b.take(w);
				q.row(y, h, &mut v, b);
				let l = out.iter_mut().zip(&v);
				match k {
					Two::Cross(t) => l.for_each(|(a, b)| *a += (*b - *a) * *t),
					Two::Light(t) => l.for_each(|(a, b)| {
						let v = (*a * *a * (1.0 - t) + *b * *b * *t).max(Vec4::ZERO);
						*a = Vec4::new(v.x.sqrt(), v.y.sqrt(), v.z.sqrt(), a.w + (b.w - a.w) * t);
					}),
					Two::Dip(t, c) => l.for_each(|(a, b)| *a = if *t < 0.5 { a.lerp(*c, t * 2.0) } else { c.lerp(*b, t * 2.0 - 1.0) }),
					Two::Wipe { t, shape, turn, soft, inward, aspect } => {
						let py = 0.5 - (y as f32 + 0.5) / h as f32;
						for (x, (a, b)) in l.enumerate() {
							let p = Vec2::new((x as f32 + 0.5) / w as f32 - 0.5, py);
							// 0 where the second picture comes first, 1 where it comes last
							let mut d = match shape {
								0 => p.dot(*turn) / (turn.x.abs() + turn.y.abs()) + 0.5,
								1 => p.dot(*turn).abs() / (turn.x.abs() + turn.y.abs()) * 2.0,
								2 => (p * Vec2::new(*aspect, 1.0)).length() * 2.0 / (aspect * aspect + 1.0).sqrt(),
								3 => (turn.y.atan2(turn.x) - (p.y).atan2(p.x * aspect)).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU,
								_ => p.abs().max_element() * 2.0,
							};
							if *inward && matches!(shape, 1 | 2 | 4) {
								d = 1.0 - d;
							}
							let s = soft.max(1.0 / w as f32);
							let k = ((t * (1.0 + s) - d) / s).clamp(0.0, 1.0);
							*a += (*b - *a) * k;
						}
					}
					Two::Add(f) => l.for_each(|(a, b)| *a = (a.xyz() + b.xyz() * *f).extend(a.w.max(b.w * f))),
					Two::Subtract(f) => l.for_each(|(a, b)| *a = (a.xyz() - b.xyz() * *f).max(Default::default()).extend(a.w)),
					Two::Multiply(f) => l.for_each(|(a, b)| *a = a.lerp(*a * *b, *f)),
					Two::Blend(f, m) => l.for_each(|(a, b)| *a = blend::blend(*m, *a, *b * *f)),
					Two::Push(..) => {}
				}
				b.spare.push(v);
			}
		}
	}
	fn flat(&self, w: usize, h: usize) -> Picture {
		if let Node::Pic(p) = self
			&& let Some(p) = p.plain()
		{
			return p.clone();
		}
		let mut px = vec![Vec4::ZERO; w * h];
		px.par_chunks_mut(w * 4).enumerate().for_each_init(Bench::default, |b, (i, r)| r.chunks_mut(w).enumerate().for_each(|(j, r)| self.row(i * 4 + j, h, r, b)));
		Picture::floats(w, h, px)
	}
}
/// A picture made row by row on all cores.
pub fn rows(w: usize, h: usize, f: impl Fn(usize, &mut [Vec4], &mut Rows) + Sync) -> Picture {
	let mut out = vec![0u8; w * h * 4];
	out.par_chunks_mut(w * 32).enumerate().for_each_init(|| (Rows::default(), vec![Vec4::ZERO; w]), |(k, t), (i, o)| {
		for (j, o) in o.chunks_mut(w * 4).enumerate() {
			f(i * 8 + j, t, k);
			o.as_chunks_mut::<4>().0.iter_mut().zip(t.iter()).for_each(|(o, c)| *o = byte4(*c));
		}
	});
	Picture::bytes(w, h, out)
}

/// What a strip shows before it is put in its place.
enum Content {
	Node(Node),
	/// a picture, the size it stands for, its part of that size (corner and pixels per pixel), whether it is opaque
	Pic { pic: Picture, size: DVec2, at: DVec2, step: DVec2, opaque: bool },
	Nothing,
}
struct Build<'a, 'b> {
	doc: &'a Document,
	scene: Id<Scene>,
	cut: Arc<Cut>,
	w: usize,
	h: usize,
	/// size of the final picture, whatever is painted now
	full: DVec2,
	fps: f64,
	ctx: &'a mut Ctx<'b>,
	depth: usize,
}
/// Width and height of the pictures of a scene.
pub fn size_of(s: &Scene) -> (usize, usize) {
	let r = &s.render;
	let k = |v: i32| ((v.max(1) as i64 * r.scale.clamp(1, 1000) as i64) / 100).max(1) as usize;
	(k(r.width), k(r.height))
}
/// The file of a strip on this computer.
pub fn place(base: Option<&Path>, p: &str) -> PathBuf {
	match p.strip_prefix("//") {
		Some(r) => base.map_or_else(|| PathBuf::from(r), |b| b.join(r)),
		None => PathBuf::from(p),
	}
}
pub fn numbered(p: &Path, n: i64) -> PathBuf {
	let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
	match (name.find('#'), name.rfind('#')) {
		(Some(a), Some(b)) => p.with_file_name(format!("{}{n:0w$}{}", &name[..a], &name[b + 1..], w = b - a + 1)),
		_ => p.into(),
	}
}
fn ease(s: &Set, t: f64) -> f64 {
	match s.s("ease").as_str() {
		"smooth" => t * t * (3.0 - 2.0 * t),
		"in" => t * t,
		"out" => 1.0 - (1.0 - t) * (1.0 - t),
		_ => t,
	}
}
/// How far a transition has come.
fn progress(s: &Strip, x: f64) -> f64 {
	let k = Set(s);
	if k.b("auto") {
		// the first and the last frame already show a little of the other picture
		ease(&k, ((x + 0.5) / s.length.max(1.0)).clamp(0.0, 1.0))
	} else {
		k.f("fade").clamp(0.0, 1.0)
	}
}
/// Frames after the beginning at which the source of a strip is looked at.
fn moment(s: &Strip, t: f64) -> f64 {
	let x = t - s.start;
	if s.strobe > 1.0 { (x / s.strobe).floor() * s.strobe } else { x }
}
/// The same for the one strip of an effect: the speed control looks elsewhere.
fn fed(c: &Cut, s: &Strip, j: usize, t: f64) -> f64 {
	if s.kind != "speed" {
		return t;
	}
	let (k, from) = (Set(s), &c.strips[j]);
	let x = t - s.start;
	from.start
		+ match k.s("control").as_str() {
			"multiply" => x * k.f("factor"),
			"frame" => k.f("frame"),
			"length" => k.f("percent") * 0.01 * from.length,
			_ => {
				let all = if from.source_length > 0.0 { from.source_length } else { from.length };
				x * all / s.length.max(1.0)
			}
		}
}
/// Picture number of numbered pictures.
fn number_at(c: &Cut, i: usize, s: &Strip, x: f64, fps: f64) -> i64 {
	let k = Set(s);
	let rate = if k.f("fps") > 0.0 { k.f("fps") / fps } else { 1.0 };
	let n = c.timing(i).picture(x, rate).max(0);
	let last = if s.source_length > 0.0 { (s.source_length * rate).round() as i64 - 1 } else { i64::MAX };
	k.f("first") as i64 + n.min(last.max(0))
}
/// A still is read smaller when it is shown much smaller.
fn reduce(size: (usize, usize), s: &Strip, full: DVec2, k: f64) -> usize {
	let fit = fit(DVec2::new(size.0 as f64, size.1 as f64), s, full);
	let z = (fit * s.scale.as_dvec2()).abs().max_element() * k;
	if z >= 0.5 || z <= 0.0 { 1 } else { 1 << (1.0 / z).log2().floor().min(6.0) as u32 }
}
fn fit(size: DVec2, s: &Strip, full: DVec2) -> DVec2 {
	let c = DVec2::new(size.x - (s.crop.x + s.crop.y) as f64, size.y - (s.crop.z + s.crop.w) as f64).max(DVec2::splat(1.0));
	let r = full / c;
	match s.fit {
		StripFit::Fit => DVec2::splat(r.min_element()),
		StripFit::Fill => DVec2::splat(r.max_element()),
		StripFit::Stretch => r,
		StripFit::Original => DVec2::ONE,
	}
}
/// Pixels of a strip's own picture (y down) to those of the final one, and the part of it that crop leaves: left, top,
/// right, bottom.
fn lay(s: &Strip, size: DVec2, full: DVec2) -> (DAffine2, [f64; 4]) {
	let c = [s.crop.x as f64, s.crop.w as f64, size.x - s.crop.y as f64, size.y - s.crop.z as f64];
	let cs = DVec2::new(c[2] - c[0], c[3] - c[1]);
	let f = fit(size, s, full);
	let pivot = (s.pivot.as_dvec2() - 0.5) * DVec2::new(1.0, -1.0) * cs;
	let z = s.scale.as_dvec2() * f * DVec2::new(if s.mirror_x { -1.0 } else { 1.0 }, if s.mirror_y { -1.0 } else { 1.0 });
	let m = DAffine2::from_translation(full * 0.5 + s.position.as_dvec2() * DVec2::new(1.0, -1.0) + pivot * f)
		* DAffine2::from_angle(-s.rotation as f64)
		* DAffine2::from_scale(z)
		* DAffine2::from_translation(-pivot - DVec2::new(c[0], c[1]) - cs * 0.5);
	(m, c)
}
/// Where the picture of a strip lies in the final one, in its pixels from the upper left corner.
#[derive(Clone, Copy, Debug)]
pub struct Outline {
	/// upper left, upper right, lower right, lower left corner of the picture itself, wherever they are now
	pub corners: [DVec2; 4],
	/// the point it turns and grows round
	pub pivot: DVec2,
	/// pixels of its own picture to those of the final one
	pub at: DAffine2,
}
/// None for strips without a picture, and when the file is missing.
pub fn outline(doc: &Document, name: &str, time: f64, base: Option<&Path>) -> Option<Outline> {
	let sc = doc.active_scene();
	let full = size_of(sc);
	let full = DVec2::new(full.0 as f64, full.1 as f64);
	let c = cut(doc, doc.scene);
	let i = c.find(name)?;
	let s = c.strip(i, time);
	let mut part = None;
	let size = match s.kind.as_str() {
		"sound" | "adjustment" => return None,
		"movie" | "image" | "images" => {
			let mut p = place(base, &s.path);
			if s.kind == "images" {
				p = numbered(&p, number_at(&c, i, &s, moment(&s, time), sc.fps));
			}
			let i = media::info(&p).ok()?;
			DVec2::new(i.width as f64, i.height as f64)
		}
		"scene" => {
			let z = size_of(doc.get(s.scene)?);
			DVec2::new(z.0 as f64, z.1 as f64)
		}
		"text" => {
			let k = 0.25;
			let p = text::title(doc, &s, time, (full.x, full.y), k)?;
			let a = DVec2::new(p.at.0 as f64, p.at.1 as f64) / k;
			let b = a + DVec2::new(p.pic.width as f64, p.pic.height as f64) / k;
			part = Some([a.x, a.y, b.x, b.y]);
			full
		}
		_ => full,
	};
	let (m, all) = lay(&s, size, full);
	let [x0, y0, x1, y1] = part.unwrap_or(all);
	let mid = DVec2::new(all[0] + all[2], all[1] + all[3]) * 0.5;
	let pivot = mid + (s.pivot.as_dvec2() - 0.5) * DVec2::new(1.0, -1.0) * DVec2::new(all[2] - all[0], all[3] - all[1]);
	Some(Outline { corners: [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| m.transform_point2(DVec2::new(x, y))), pivot: m.transform_point2(pivot), at: m })
}
/// The film a strip shows, or the first of its numbered pictures, and which of its pictures it shows at a frame, from 0.
pub fn picture_of(doc: &Document, name: &str, time: f64, base: Option<&Path>) -> Option<(PathBuf, i64)> {
	let sc = doc.active_scene();
	let c = cut(doc, doc.scene);
	let i = c.find(name)?;
	let s = &c.strips[i];
	let p = place(base, &s.path);
	match s.kind.as_str() {
		"movie" => { let n = media::info(&p).ok()?; Some((p, c.timing(i).picture(moment(s, time), n.fps / sc.fps))) }
		"images" => { let first = Set(s).f("first") as i64; Some((numbered(&p, first), number_at(&c, i, s, moment(s, time), sc.fps) - first)) }
		_ => None,
	}
}
/// Files a moment of the edit needs.
pub fn wants(doc: &Document, scene: Id<Scene>, time: f64, size: (usize, usize), base: Option<&Path>, draft: bool) -> Vec<Want> {
	let mut out = Vec::new();
	let Some(sc) = doc.get(scene) else { return out };
	let (fw, fh) = size_of(sc);
	let k = size.1 as f64 / fh.max(1) as f64;
	let c = cut(doc, scene);
	fn go(c: &Cut, i: usize, t: f64, deep: usize, f: &mut dyn FnMut(usize, f64)) {
		f(i, t);
		let s = &c.strips[i];
		if deep > 16 {
			return;
		}
		if s.kind == "meta" {
			let inner = Set(s).f("origin") + c.timing(i).at(moment(s, t));
			c.on(&s.name, inner).for_each(|j| go(c, j, inner, deep + 1, f));
		}
		if s.kind == "multicam" {
			let n = Set(&c.strip(i, t)).f("channel") as i32;
			c.members(&s.meta).iter().copied().filter(|j| c.strips[*j].channel == n && *j != i && t >= c.strips[*j].start && t < c.strips[*j].end()).for_each(|j| go(c, j, t, deep + 1, f));
		}
		if s.sources.is_empty() {
			return;
		}
		let s = c.strip(i, t);
		s.sources.iter().filter_map(|n| c.find(n)).filter(|j| *j != i).for_each(|j| go(c, j, fed(c, &s, j, t), deep + 1, f));
	}
	let mut one = |i: usize, t: f64| {
		let s = &c.strips[i];
		let x = moment(s, t);
		match s.kind.as_str() {
			"movie" => {
				let p = place(base, &s.path);
				if let Ok(n) = media::info(&p) {
					let q = if draft { media::proxy(&p) } else { None };
					out.push(Want::Film(q.unwrap_or(p), c.timing(i).picture(x, n.fps / sc.fps)));
				}
			}
			"image" | "images" => {
				let mut p = place(base, &s.path);
				if s.kind == "images" {
					p = numbered(&p, number_at(&c, i, s, x, sc.fps));
				}
				if let Ok(n) = media::info(&p) {
					out.push(Want::Still(p, reduce((n.width, n.height), &c.strip(i, t), DVec2::new(fw as f64, fh as f64), k)));
				}
			}
			_ => {}
		}
	};
	c.on("", time).for_each(|i| go(&c, i, time, 0, &mut one));
	out
}

impl Build<'_, '_> {
	fn k(&self) -> f64 {
		self.h as f64 / self.full.y
	}
	fn trouble(&mut self, s: &Strip, e: impl std::fmt::Display) {
		super::note(&mut self.ctx.problems, format!("{}: {e}", s.name));
	}
	/// Everything in a meta strip ("" = the timeline) at a frame.
	fn stack(&mut self, meta: &str, t: f64) -> Node {
		let c = self.cut.clone();
		let list: Vec<usize> = c.on(meta, t).collect();
		self.pile(&list, t)
	}
	fn pile(&mut self, list: &[usize], t: f64) -> Node {
		let c = self.cut.clone();
		// strips that hide everything below, found without opening a file: only films are sure to be opaque
		let mut from = 0;
		for (k, i) in list.iter().enumerate() {
			let s = &c.strips[*i];
			if s.kind == "movie" && !c.moves(*i) && s.opacity >= 1.0 && s.blend == BlendMode::Normal && s.modifiers.is_empty() && (s.fade_in, s.fade_out) == (0.0, 0.0) && s.fit == StripFit::Stretch && still_placed(s) {
				from = k;
			}
		}
		let mut l: Vec<Layer> = Vec::new();
		for i in &list[from..] {
			let s = c.strip(*i, t);
			let o = (s.opacity as f64).clamp(0.0, 1.0) * sound::fade(&s, t - s.start + if s.length > 1.0 { 0.5 } else { 0.0 });
			if o <= 0.0 {
				continue;
			}
			if s.kind == "adjustment" {
				self.adjust(&s, &mut l, o as f32, t);
				continue;
			}
			let n = self.strip(*i, &s, t, t);
			if !matches!(n, Node::Clear) {
				l.push(Layer::Over(n, o as f32, s.blend));
			}
		}
		match l.len() {
			0 => Node::Clear,
			1 if matches!(&l[0], Layer::Over(_, o, _) if *o >= 1.0) => {
				let Some(Layer::Over(n, ..)) = l.pop() else { unreachable!() };
				n
			}
			_ => Node::Stack(l),
		}
	}
	fn adjust(&mut self, s: &Strip, l: &mut Vec<Layer>, o: f32, t: f64) {
		let at = DAffine2::from_scale(DVec2::new(1.0 / self.w as f64, 1.0 / self.h as f64));
		let mut ops = tone(s);
		for m in s.modifiers.iter().filter(|m| m.show_render) {
			match self.op(m, at, t) {
				Ok(Some(v)) => ops.extend(v),
				Ok(None) => {
					// it needs the whole picture so far
					if !ops.is_empty() {
						l.push(Layer::Change(grade::join(std::mem::take(&mut ops)), 1.0));
					}
					let below = Node::Stack(std::mem::take(l));
					let covers = below.covers();
					let p = below.flat(self.w, self.h);
					let made = self.effect(m, p.clone(), covers, t);
					let same = |p: Picture| self.same(p, covers);
					let (a, b) = (same(p), same(made));
					l.push(Layer::Over(if o < 1.0 { Node::Two(Box::new(a), Box::new(b), Two::Cross(o)) } else { b }, 1.0, BlendMode::Normal));
				}
				Err(e) => self.trouble(s, format!("{}: {e:#}", m.name)),
			}
		}
		if !ops.is_empty() {
			l.push(Layer::Change(grade::join(ops), o));
		}
	}
	/// A picture as large as the frame.
	fn same(&self, p: Picture, opaque: bool) -> Node {
		let part = [0.0, 0.0, p.width as f64, p.height as f64];
		Node::Pic(Box::new(Placed::new(p, DAffine2::IDENTITY, part, StripFilter::Auto, opaque, self.w, self.h)))
	}
	/// Colour operations of a modifier; None for those that need the whole picture.
	fn op(&mut self, m: &Modifier, at: DAffine2, t: f64) -> Result<Option<Vec<Op>>> {
		if self.sounds(m) {
			return Ok(Some(Vec::new()));
		}
		let base = self.ctx.base;
		if m.kind == "mask" && Of(m).s("shape") == "strip" {
			let a = self.bright(&Of(m).s("strip"), t)?;
			return Ok(Some(vec![Op::Alpha(a, Of(m).b("invert"))]));
		}
		let Some(l) = grade::op(m, at, (self.w as f64 / self.h as f64) as f32, &|p| place(base, p))? else {
			if r3d_core::defs::def(r3d_core::DefKind::StripModifier, &m.kind).is_none() {
				bail!("there is no modifier of the kind '{}'", m.kind);
			}
			return Ok(None);
		};
		let by = Of(m).s("mask_strip");
		Ok(Some(if by.is_empty() || l.is_empty() { l } else { vec![Op::Within(self.bright(&by, t)?, l)] }))
	}
	fn sounds(&self, m: &Modifier) -> bool {
		r3d_core::defs::def(r3d_core::DefKind::StripModifier, &m.kind).is_some_and(|d| d.category == "Sound")
	}
	/// How bright a strip is, pixel by pixel; also when it is muted.
	fn bright(&mut self, name: &str, t: f64) -> Result<Arc<Vec<f32>>> {
		if name.is_empty() {
			bail!("it has no strip to take the mask from");
		}
		let i = self.cut.find(name).ok_or_else(|| anyhow!("there is no strip '{name}'"))?;
		if self.depth > 24 {
			bail!("the strip '{name}' masks itself");
		}
		let c = self.cut.clone();
		self.depth += 1;
		let n = self.strip(i, &c.strip(i, t), t, t);
		self.depth -= 1;
		let p = n.flat(self.w, self.h).vec4();
		Ok(Arc::new(p.par_iter().map(|c| c.xyz().dot(r3d_core::glam::Vec3::new(0.2126, 0.7152, 0.0722)).clamp(0.0, 1.0)).collect()))
	}
	/// Blur, glow, shadows and the like on a whole picture.
	fn effect(&mut self, m: &Modifier, p: Picture, covers: bool, t: f64) -> Picture {
		let (w, h, k) = (self.w, self.h, self.k() as f32);
		let by = Of(m).s("mask_strip");
		let was = (!by.is_empty()).then(|| p.clone());
		let of = Of(m);
		let mut out = if m.kind == "sharpen" {
			let size = of.f("size") as f32 * k;
			let v = p.vec4();
			let soft = blur(v.clone(), w, h, size, size, covers);
			let a = of.f("amount") as f32;
			Picture::floats(w, h, v.par_iter().zip(&soft).map(|(v, s)| (v.xyz() + (v.xyz() - s.xyz()) * a).max(Default::default()).extend(v.w)).collect())
		} else if m.kind == "blur" {
			let x = of.f("size") as f32 * k;
			let y = of.f("size_y") as f32 * k;
			Picture::floats(w, h, blur(p.vec4(), w, h, x, if y < 0.0 { x } else { y }, covers))
		} else {
			let whole = Rect::new(0, 0, w as i32, h as i32);
			let pix = Pix { at: whole, px: p.vec4() };
			let place = Place { scale: k, origin: Vec2::new(w as f32, h as f32) * 0.5, encoded: true, keep: whole.grow((w.max(h) / 4) as i32), ..Default::default() };
			let r = effects::run(std::slice::from_ref(m), &place, pix, true);
			let mut v = vec![Vec4::ZERO; w * h];
			v.par_chunks_mut(w).enumerate().for_each(|(y, o)| o.iter_mut().enumerate().for_each(|(x, o)| *o = r.get(x as i32, y as i32)));
			Picture::floats(w, h, v)
		};
		if let Some(was) = was {
			match self.bright(&by, t) {
				Ok(b) => {
					let (a, c) = (was.vec4(), out.vec4());
					out = Picture::floats(w, h, a.par_iter().zip(&c).zip(&*b).map(|((a, c), k)| *a + (*c - *a) * *k).collect());
				}
				Err(e) => super::note(&mut self.ctx.problems, format!("{}: {e:#}", m.name)),
			}
		}
		out
	}
	/// A strip in its place, without its opacity. `t` = the moment of its source, `now` = that of its keys.
	fn strip(&mut self, i: usize, s: &Strip, t: f64, now: f64) -> Node {
		if self.depth > 32 {
			self.trouble(s, "effects work on themselves");
			return Node::Clear;
		}
		self.depth += 1;
		let r = self.content(i, s, t, now);
		self.depth -= 1;
		let what = match r {
			Ok(c) => c,
			Err(e) => {
				self.trouble(s, format!("{e:#}"));
				return Node::Clear;
			}
		};
		let (full, k) = (self.full, self.k());
		let kx = self.w as f64 / full.x;
		let into = |size: DVec2| {
			let (m, c) = lay(s, size, full);
			(DAffine2::from_scale(DVec2::new(kx, k)) * m, c)
		};
		let (mut n, unit) = match what {
			Content::Nothing => return Node::Clear,
			Content::Node(n) if still_placed(s) => (n, DAffine2::from_scale(DVec2::new(1.0 / self.w as f64, 1.0 / self.h as f64))),
			Content::Node(n) => {
				let covers = n.covers();
				let p = n.flat(self.w, self.h);
				let (m, c) = into(full);
				let q = m * DAffine2::from_scale(DVec2::new(1.0 / kx, 1.0 / k));
				let part = [c[0] * kx, c[1] * k, c[2] * kx, c[3] * k];
				(Node::Pic(Box::new(Placed::new(p, q, part, s.filter, covers, self.w, self.h))), DAffine2::from_scale(1.0 / full) * m.inverse())
			}
			Content::Pic { pic, size, at, step, opaque } => {
				let (m, c) = into(size);
				let part = [(c[0] - at.x) / step.x, (c[1] - at.y) / step.y, (c[2] - at.x) / step.x, (c[3] - at.y) / step.y];
				let q = m * DAffine2::from_translation(at) * DAffine2::from_scale(step);
				(Node::Pic(Box::new(Placed::new(pic, q, part, s.filter, opaque, self.w, self.h))), DAffine2::from_scale(1.0 / size) * m.inverse())
			}
		};
		let mut ops = tone(s);
		for m in s.modifiers.iter().filter(|m| m.show_render) {
			match self.op(m, unit, now) {
				Ok(Some(l)) => ops.extend(l),
				Ok(None) => {
					let v = if ops.is_empty() { n } else { Node::Ops(Box::new(n), grade::join(std::mem::take(&mut ops))) };
					let covers = v.covers();
					let p = self.effect(m, v.flat(self.w, self.h), covers, now);
					n = self.same(p, covers && !matches!(m.kind.as_str(), "swirl" | "wave" | "ripple" | "turbulence"));
				}
				Err(e) => self.trouble(s, format!("{}: {e:#}", m.name)),
			}
		}
		if ops.is_empty() { n } else { Node::Ops(Box::new(n), grade::join(ops)) }
	}
	/// A strip as an effect gets it.
	fn input(&mut self, s: &Strip, k: usize, t: f64) -> Result<Node> {
		let c = self.cut.clone();
		let name = s.sources.get(k).map(String::as_str).unwrap_or("");
		let Some(j) = c.find(name) else {
			bail!("{}", if name.is_empty() { "it has no strip to work on".into() } else { format!("the strip '{name}' it works on is gone") });
		};
		let at = fed(&c, s, j, t);
		let q = c.strip(j, t);
		let n = self.strip(j, &q, at, t);
		// one that a transition reaches into is there completely
		let inside = t >= q.start && t < q.end();
		let o = q.opacity.clamp(0.0, 1.0) * if inside { sound::fade(&q, t - q.start + 0.5) as f32 } else { 1.0 };
		Ok(if o < 1.0 { Node::Fade(Box::new(n), o) } else { n })
	}
	fn content(&mut self, i: usize, s: &Strip, t: f64, now: f64) -> Result<Content> {
		let c = self.cut.clone();
		let x = moment(s, t);
		let k = Set(s);
		let z = self.k();
		let of = |pic: Picture, size: DVec2, opaque: bool| {
			let step = DVec2::new(size.x / pic.width as f64, size.y / pic.height as f64);
			Content::Pic { pic, size, at: DVec2::ZERO, step, opaque }
		};
		Ok(match s.kind.as_str() {
			"movie" => {
				let p = place(self.ctx.base, &s.path);
				let i_ = media::info(&p)?;
				if i_.fps <= 0.0 {
					bail!("{} has no pictures", p.display());
				}
				let n = c.timing(i).picture(x, i_.fps / self.fps);
				let small = if self.ctx.draft { media::proxy(&p) } else { None };
				let f = media::film(small.as_deref().unwrap_or(&p), n)?;
				of(Picture::film(f), DVec2::new(i_.width as f64, i_.height as f64), true)
			}
			"image" | "images" => {
				let mut p = place(self.ctx.base, &s.path);
				if s.kind == "images" {
					let n = number_at(&c, i, s, x, self.fps);
					let want = numbered(&p, n);
					let hold = k.s("missing") != "gap";
					let first = k.f("first") as i64;
					let there = if media::file(&want).is_some() { Some(want.clone()) } else if hold { (first.max(n - 500)..n).rev().map(|n| numbered(&p, n)).find(|p| media::file(p).is_some()) } else { None };
					if there.as_ref() != Some(&want) {
						self.trouble(s, format!("the picture {} is missing", want.display()));
					}
					let Some(q) = there else { return Ok(Content::Nothing) };
					p = q;
				}
				let i_ = media::info(&p)?;
				let r = reduce((i_.width, i_.height), s, self.full, z);
				let (pic, opaque) = media::still(&p, r)?;
				// the last squares of a reduced picture may reach beyond it
				let step = DVec2::splat(r as f64);
				Content::Pic { pic, size: DVec2::new(i_.width as f64, i_.height as f64), at: DVec2::ZERO, step, opaque }
			}
			"scene" => {
				let sc = self.doc.get(s.scene).ok_or_else(|| anyhow!("it has no scene; choose one"))?;
				let time = sc.frame_start as f64 + c.timing(i).at(x) / self.fps * sc.fps;
				let (sw, sh) = size_of(sc);
				let size = DVec2::new(sw as f64, sh as f64);
				let f = (fit(size, s, self.full) * z).max_element().min(1.0);
				let (w, h) = (((sw as f64 * f).round() as usize).max(1), ((sh as f64 * f).round() as usize).max(1));
				if k.s("input") == "sequencer" {
					if s.scene == self.scene || self.depth > 8 {
						bail!("a scene cannot show itself");
					}
					let clear = std::mem::replace(&mut self.ctx.transparent, true);
					let d = self.depth;
					let p = whole(self.doc, s.scene, time, (w, h), self.ctx, d + 1);
					self.ctx.transparent = clear;
					let o = p.opaque();
					of(p, size, o)
				} else {
					let transparent = k.b("transparent");
					let p = (self.ctx.scene)(&Shot { doc: self.doc, scene: s.scene, time, camera: s.camera, width: w, height: h, transparent, quick: self.ctx.quick })?;
					let o = !transparent || p.opaque();
					of(p, size, o)
				}
			}
			"drawing" => {
				if self.doc.get(s.drawing).is_none() {
					bail!("it has no drawing; choose one");
				}
				let time = if k.f("first") == 0.0 { now } else { k.f("first") + c.timing(i).at(x) };
				match text::drawing(self.doc, s.drawing, time, self.w, self.h, k.b("paper")) {
					Some(p) => of(p, self.full, false),
					None => Content::Nothing,
				}
			}
			"text" => {
				let q = s.scale.abs().max_element() as f64;
				let q = if c.moves(i) { (q.max(1e-3).log2() * 2.0).ceil().mul_add(0.5, 0.0).exp2() } else { q }.clamp(0.01, 16.0);
				match text::title(self.doc, s, now, (self.full.x, self.full.y), z * q) {
					Some(p) => {
						let step = DVec2::splat(1.0 / (z * q));
						Content::Pic { at: DVec2::new(p.at.0 as f64, p.at.1 as f64) * step, step, size: self.full, pic: p.pic, opaque: false }
					}
					None => Content::Nothing,
				}
			}
			"color" => {
				let a = text::plain(k.v("color").vec4());
				Content::Node(match k.s("gradient").as_str() {
					"none" => Node::Color(a),
					g => {
						let b = text::plain(k.v("color_to").vec4());
						let mid = DAffine2::from_translation(DVec2::new(-(self.w as f64) * 0.5, -(self.h as f64) * 0.5));
						if g == "radial" {
							Node::Gradient(a, b, DAffine2::from_scale(DVec2::splat(2.0 / DVec2::new(self.w as f64, self.h as f64).length())) * mid, true)
						} else {
							let (sn, cs) = k.f("angle").sin_cos();
							let d = DVec2::new(-sn, -cs);
							let long = d.x.abs() * self.w as f64 + d.y.abs() * self.h as f64;
							let m = DAffine2::from_cols(DVec2::new(d.x / long, 0.0), DVec2::new(d.y / long, 0.0), DVec2::new(0.5, 0.0));
							Node::Gradient(a, b, m * mid, false)
						}
					}
				})
			}
			"meta" => {
				let inner = k.f("origin") + c.timing(i).at(x);
				Content::Node(self.stack(&s.name, inner))
			}
			"multicam" => {
				let n = k.f("channel") as i32;
				let l: Vec<usize> = c.members(&s.meta).iter().copied().filter(|j| { let q = &c.strips[*j]; q.channel == n && *j != i && q.kind != "sound" && now >= q.start && now < q.end() }).collect();
				Content::Node(self.pile(&l, now))
			}
			"glow" | "blur" => {
				let n = self.input(s, 0, now)?;
				let covers = n.covers();
				let v = n.flat(self.w, self.h).vec4();
				let (w, h) = (self.w, self.h);
				if s.kind == "blur" {
					let b = k.v("size").vec2() * z as f32;
					Content::Node(self.same(Picture::floats(w, h, blur(v, w, h, b.x, b.y, covers)), covers))
				} else {
					let th = k.f("threshold") as f32;
					let bright: Vec<Vec4> = v.par_iter().map(|c| { let l = c.xyz().dot(r3d_core::glam::Vec3::new(0.2126, 0.7152, 0.0722)); *c * ((l - th) / (1.0 - th).max(0.01)).clamp(0.0, 1.0) }).collect();
					let r = k.f("size") as f32 * z as f32;
					let g = blur(bright, w, h, r, r, covers);
					let f = k.f("intensity") as f32;
					let only = k.b("only");
					// screen: light on light never gets harsh
					let o = v.par_iter().zip(&g).map(|(v, g)| { let g = *g * f; if only { g.min(Vec4::ONE) } else { let c = v.xyz() + g.xyz() - v.xyz().min(Vec4::ONE.xyz()) * g.xyz().min(Vec4::ONE.xyz()); c.extend(v.w.max(g.w.min(1.0))) } }).collect();
					Content::Node(self.same(Picture::floats(w, h, o), covers && !only))
				}
			}
			"transform" => {
				let n = self.input(s, 0, now)?;
				let q = Strip { position: k.v("position").vec2(), scale: k.v("scale").vec2(), rotation: k.f("rotation") as f32, ..Default::default() };
				if still_placed(&q) {
					Content::Node(n)
				} else {
					let covers = n.covers();
					let p = n.flat(self.w, self.h);
					let mid = DVec2::new(self.w as f64, self.h as f64) * 0.5;
					let m = DAffine2::from_translation(mid + q.position.as_dvec2() * DVec2::new(z, -z)) * DAffine2::from_angle(-q.rotation as f64) * DAffine2::from_scale(q.scale.as_dvec2()) * DAffine2::from_translation(-mid);
					let part = [0.0, 0.0, self.w as f64, self.h as f64];
					Content::Node(Node::Pic(Box::new(Placed::new(p, m, part, StripFilter::Auto, covers, self.w, self.h))))
				}
			}
			"speed" => Content::Node(self.input(s, 0, now)?),
			kind if inputs(kind) == Some(2) => {
				let (a, b) = (self.input(s, 0, now)?, self.input(s, 1, now)?);
				let p = if transition(kind) { progress(s, x) as f32 } else { k.f("strength").clamp(0.0, 1.0) as f32 };
				let (w, h) = (self.w as i64, self.h as i64);
				let two = match kind {
					"cross" => Two::Cross(p),
					"gamma_cross" => Two::Light(p),
					"dip" => Two::Dip(p, text::plain(k.v("color").vec4())),
					"wipe" => {
						let shape = match k.s("shape").as_str() { "single" => 0, "double" => 1, "iris" => 2, "clock" => 3, _ => 4 };
						let turn = Vec2::from_angle(k.f("angle") as f32 + if shape == 3 { std::f32::consts::FRAC_PI_2 } else { 0.0 });
						Two::Wipe { t: p, shape, turn, soft: k.f("blur") as f32, inward: k.s("direction") == "out", aspect: self.w as f32 / self.h as f32 }
					}
					"push" => {
						let go = |n: i64| (n as f64 * p as f64).round() as i64;
						let (a, b) = match k.s("from").as_str() {
							"left" => ((go(w), 0), (go(w) - w, 0)),
							"top" => ((0, go(h)), (0, go(h) - h)),
							"bottom" => ((0, -go(h)), (0, h - go(h))),
							_ => ((-go(w), 0), (w - go(w), 0)),
						};
						Two::Push(if k.b("cover") { (0, 0) } else { a }, b)
					}
					"zoom" => {
						let most = k.f("amount").max(1.0);
						let grown = |n: Node, z: f64| {
							let covers = n.covers();
							let p = n.flat(self.w, self.h);
							let mid = DVec2::new(self.w as f64, self.h as f64) * 0.5;
							let m = DAffine2::from_translation(mid) * DAffine2::from_scale(DVec2::splat(z)) * DAffine2::from_translation(-mid);
							Node::Pic(Box::new(Placed::new(p, m, [0.0, 0.0, self.w as f64, self.h as f64], StripFilter::Auto, covers, self.w, self.h)))
						};
						let (a, b) = (grown(a, 1.0 + (most - 1.0) * p as f64), grown(b, most - (most - 1.0) * p as f64));
						return Ok(Content::Node(Node::Two(Box::new(a), Box::new(b), Two::Cross(p))));
					}
					"add" => Two::Add(p),
					"subtract" => Two::Subtract(p),
					"multiply" => Two::Multiply(p),
					"alpha_under" => return Ok(Content::Node(Node::Two(Box::new(if p < 1.0 { Node::Fade(Box::new(b), p) } else { b }), Box::new(a), Two::Blend(1.0, BlendMode::Normal)))),
					"alpha_over" => Two::Blend(p, BlendMode::Normal),
					_ => Two::Blend(p, BlendMode::from_name(&k.s("mode")).unwrap_or_default()),
				};
				Content::Node(Node::Two(Box::new(a), Box::new(b), two))
			}
			"adjustment" | "sound" => Content::Nothing,
			other => bail!("there is no strip of the kind '{other}'"),
		})
	}
}
/// Nothing moves it from its place.
fn still_placed(s: &Strip) -> bool {
	s.position == Vec2::ZERO && s.scale == Vec2::ONE && s.rotation == 0.0 && !s.mirror_x && !s.mirror_y && s.crop == Vec4::ZERO
}
fn tone(s: &Strip) -> Vec<Op> {
	if s.saturation == 1.0 && s.gain == 1.0 { Vec::new() } else { vec![grade::saturate(s.saturation, s.gain)] }
}
/// Gaussian blur. A picture that fills the frame goes on beyond its borders, so that they do not get dark.
fn blur(v: Vec<Vec4>, w: usize, h: usize, x: f32, y: f32, covers: bool) -> Vec<Vec4> {
	if x < 0.05 && y < 0.05 {
		return v;
	}
	let (ex, ey) = if covers { (((x * 3.0).ceil() as usize).min(w), ((y * 3.0).ceil() as usize).min(h)) } else { (0, 0) };
	let at = Rect::new(-(ex as i32), -(ey as i32), (w + ex) as i32, (h + ey) as i32);
	let mut p = Pix::new(at);
	let pw = w + 2 * ex;
	p.px.par_chunks_mut(pw).enumerate().for_each(|(j, o)| {
		let r = &v[j.saturating_sub(ey).min(h - 1) * w..][..w];
		o[..ex].fill(r[0]);
		o[ex..ex + w].copy_from_slice(r);
		o[ex + w..].fill(r[w - 1]);
	});
	let p = effects::gauss(p, x, y);
	let mut out = v;
	out.par_chunks_mut(w).enumerate().for_each(|(j, o)| {
		let r = p.row(j as i32);
		let a = (-p.at.x0) as usize;
		o.copy_from_slice(&r[a..a + w]);
	});
	if covers {
		out.par_iter_mut().for_each(|c| c.w = 1.0);
	}
	out
}

static MADE: LazyLock<Mutex<Cache<u64, Picture>>> = LazyLock::new(Default::default);
/// Forget finished pictures.
pub fn close() {
	MADE.lock().clear();
}
/// Changes with everything a scene strip can show.
fn scene_mark(doc: &Document, id: Id<Scene>, h: &mut FxHasher) {
	(doc.objects.stamp(), doc.meshes.stamp(), doc.curves.stamp(), doc.lights.stamp(), doc.cameras.stamp(), doc.materials.stamp(), doc.worlds.stamp()).hash(h);
	(doc.images.stamp(), doc.node_groups.stamp(), doc.actions.stamp(), doc.armatures.stamp(), doc.lattices.stamp(), doc.drawings.stamp(), doc.volumes.stamp(), doc.hairs.stamp()).hash(h);
	if let Some(s) = doc.get(id) {
		let mut s = s.clone();
		s.strips = Default::default();
		(s.frame, s.active_strip) = Default::default();
		serde_json::to_string(&s).unwrap_or_default().hash(h);
	}
}
/// A number for what shows at a time: equal numbers, equal pictures.
fn sign(doc: &Document, scene: Id<Scene>, time: f64, base: Option<&Path>, depth: usize, h: &mut FxHasher) {
	let Some(sc) = doc.get(scene) else { return };
	let c = cut(doc, scene);
	size_of(sc).hash(h);
	#[allow(clippy::too_many_arguments)]
	fn one(doc: &Document, c: &Cut, i: usize, t: f64, now: f64, fps: f64, base: Option<&Path>, depth: usize, h: &mut FxHasher) {
		let s = &c.strips[i];
		c.mark(i).hash(h);
		if depth > 24 {
			return;
		}
		let x = moment(s, t);
		if c.moves(i) || x < s.fade_in || s.length - x < s.fade_out + 1.0 && s.fade_out > 0.0 {
			now.to_bits().hash(h);
		}
		for m in &s.modifiers {
			for k in ["strip", "mask_strip", "file"] {
				let n = m.params.get(k).and_then(|v| v.as_str()).unwrap_or("");
				if k == "file" {
					media::file(&place(base, n)).hash(h);
				} else if let Some(j) = c.find(n).filter(|j| *j != i) {
					one(doc, c, j, now, now, fps, base, depth + 1, h);
				}
			}
		}
		match s.kind.as_str() {
			"movie" => {
				let p = place(base, &s.path);
				media::file(&p).hash(h);
				c.timing(i).picture(x, media::info(&p).map_or(1.0, |i| i.fps) / fps).hash(h);
			}
			"image" => media::file(&place(base, &s.path)).hash(h),
			"images" => {
				let n = number_at(c, i, s, x, fps);
				(n, media::file(&numbered(&place(base, &s.path), n))).hash(h);
			}
			"scene" => {
				c.timing(i).at(x).to_bits().hash(h);
				if Set(s).s("input") == "sequencer" && s.scene != c.scene {
					let sc = doc.get(s.scene).map_or((0.0, 1.0), |s| (s.frame_start as f64, s.fps));
					sign(doc, s.scene, sc.0 + c.timing(i).at(x) / fps * sc.1, base, depth + 4, h);
				} else {
					scene_mark(doc, s.scene, h);
				}
			}
			"drawing" => (doc.drawings.slot(s.drawing).map(|s| s.stamp), doc.actions.stamp(), now.to_bits(), x.to_bits()).hash(h),
			"text" if Set(s).s("text").contains('{') => (now.to_bits(), doc.stamp()).hash(h),
			"text" => doc.fonts.stamp().hash(h),
			"color" | "adjustment" => {}
			"meta" => {
				let inner = Set(s).f("origin") + c.timing(i).at(x);
				c.on(&s.name, inner).for_each(|j| one(doc, c, j, inner, inner, fps, base, depth + 1, h));
			}
			"multicam" => {
				let n = Set(&c.strip(i, now)).f("channel") as i32;
				c.members(&s.meta).iter().copied().filter(|j| { let q = &c.strips[*j]; q.channel == n && *j != i && now >= q.start && now < q.end() }).for_each(|j| one(doc, c, j, now, now, fps, base, depth + 1, h));
			}
			_ => {
				now.to_bits().hash(h);
				let s = c.strip(i, now);
				s.sources.iter().filter_map(|n| c.find(n)).filter(|j| *j != i).for_each(|j| one(doc, c, j, fed(c, &s, j, now), now, fps, base, depth + 1, h));
			}
		}
	}
	c.on("", time).for_each(|i| one(doc, &c, i, time, time, sc.fps, base, depth, h));
}
fn whole(doc: &Document, scene: Id<Scene>, time: f64, (w, h): (usize, usize), ctx: &mut Ctx, depth: usize) -> Picture {
	let (w, h) = (w.max(1), h.max(1));
	let mut hash = FxHasher::default();
	(w, h, ctx.draft, ctx.transparent, ctx.deep, scene.idx).hash(&mut hash);
	sign(doc, scene, time, ctx.base, depth, &mut hash);
	let key = hash.finish();
	if let Some(p) = MADE.lock().get(&key) {
		return p;
	}
	let Some(sc) = doc.get(scene) else { return Picture::bytes(w, h, vec![0; w * h * 4]) };
	// every file of this moment is read at once, films beside each other
	media::load_all(&wants(doc, scene, time, (w, h), ctx.base, ctx.draft));
	let full = size_of(sc);
	let troubles = ctx.problems.len();
	let mut b = Build { doc, scene, cut: cut(doc, scene), w, h, full: DVec2::new(full.0 as f64, full.1 as f64), fps: sc.fps.max(0.01), ctx, depth };
	let n = b.stack("", time);
	let clear = ctx.transparent;
	let p = match &n {
		Node::Pic(p) if p.plain().is_some_and(|p| !matches!(p.px, Pixels::Floats(_))) && !ctx.deep => p.plain().unwrap().clone(),
		_ if ctx.deep => {
			let mut p = n.flat(w, h).vec4();
			if !clear {
				p.par_iter_mut().for_each(|c| c.w = 1.0);
			}
			Picture::floats(w, h, p)
		}
		_ => {
			let mut out = vec![0u8; w * h * 4];
			out.par_chunks_mut(w * 32).enumerate().for_each_init(|| (Bench::default(), vec![Vec4::ZERO; w]), |(b, t), (i, o)| {
				for (j, o) in o.chunks_mut(w * 4).enumerate() {
					n.row(i * 8 + j, h, t, b);
					let o = o.as_chunks_mut::<4>().0.iter_mut().zip(t.iter());
					if clear {
						o.for_each(|(o, c)| *o = byte4(*c));
					} else {
						o.for_each(|(o, c)| {
							let v = c.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5;
							*o = [v.x as u8, v.y as u8, v.z as u8, 255];
						});
					}
				}
			});
			Picture::bytes(w, h, out)
		}
	};
	if ctx.problems.len() == troubles {
		let limit = (media::limit() / 3).max(p.size_in_bytes() * 2);
		MADE.lock().put(key, p.clone(), p.size_in_bytes(), limit);
	}
	p
}
/// The edit of the active scene at a frame, `size` pixels large. Colours are as a screen shows them; the film curve of
/// the scene is not used, scenes in the edit come with their own.
pub fn frame(doc: &Document, time: f64, size: (usize, usize), ctx: &mut Ctx) -> Picture {
	whole(doc, doc.scene, time, size, ctx, 0)
}
/// The same for any scene.
pub fn frame_of(doc: &Document, scene: Id<Scene>, time: f64, size: (usize, usize), ctx: &mut Ctx) -> Picture {
	whole(doc, scene, time, size, ctx, 0)
}
/// A number for what the edit of a scene shows at a frame: equal numbers, equal pictures.
pub fn mark(doc: &Document, scene: Id<Scene>, time: f64, base: Option<&Path>) -> u64 {
	let mut h = FxHasher::default();
	sign(doc, scene, time, base, 0, &mut h);
	h.finish()
}
/// Read what the next frames need, in the background.
pub fn ahead(doc: &Document, from: f64, count: usize, step: f64, size: (usize, usize), base: Option<&Path>, draft: bool) {
	let l = (0..count).flat_map(|i| wants(doc, doc.scene, from + i as f64 * step, size, base, draft)).filter(|w| !w.here()).collect();
	media::prefetch(l);
}
/// Straight scene light to a colour as it is shown.
pub fn encode(c: Vec4) -> Vec4 {
	show((c.xyz() * c.w).extend(c.w))
}
