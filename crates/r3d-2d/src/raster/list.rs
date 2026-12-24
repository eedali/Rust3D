//! What is to be painted, in pixels, and the painter. The picture is cut into bands that are painted in parallel; every
//! band runs through the list from bottom to top, so groups only need memory for one band.
use super::blend::{blend, over};
use super::cover::{BLOCK, Cover, Span};
use super::ink::Ink;
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::{BlendMode, FillRule};
use rayon::prelude::*;
use std::sync::Arc;

/// Rows of a band.
pub const BAND: i32 = 32;

/// Whole pixels, the right and bottom ones left out.
#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq)]
pub struct Rect {
	pub x0: i32,
	pub y0: i32,
	pub x1: i32,
	pub y1: i32,
}
impl Rect {
	pub const NONE: Rect = Rect { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN };
	pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
		Rect { x0, y0, x1, y1 }
	}
	pub fn of(a: Vec2, b: Vec2) -> Rect {
		let f = |v: f32| v.clamp(-1e8, 1e8);
		Rect { x0: f(a.x).floor() as i32, y0: f(a.y).floor() as i32, x1: f(b.x).ceil() as i32 + 1, y1: f(b.y).ceil() as i32 + 1 }
	}
	pub fn empty(&self) -> bool {
		self.x0 >= self.x1 || self.y0 >= self.y1
	}
	pub fn w(&self) -> usize {
		(self.x1 as i64 - self.x0 as i64).max(0) as usize
	}
	pub fn h(&self) -> usize {
		(self.y1 as i64 - self.y0 as i64).max(0) as usize
	}
	pub fn and(&self, o: &Rect) -> Rect {
		Rect { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) }
	}
	pub fn or(&self, o: &Rect) -> Rect {
		Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
	}
	pub fn grow(&self, d: i32) -> Rect {
		if self.empty() { *self } else { Rect { x0: self.x0.saturating_sub(d), y0: self.y0.saturating_sub(d), x1: self.x1.saturating_add(d), y1: self.y1.saturating_add(d) } }
	}
}

/// A painted region: premultiplied linear light, rows from top to bottom.
///
/// Large ones give their memory to the next: getting fresh pages from the system takes longer than painting them.
#[derive(Clone, Debug)]
pub struct Pix {
	pub at: Rect,
	pub px: Vec<Vec4>,
}
const LARGE: usize = 1 << 16;
static SPARE: parking_lot::Mutex<Vec<Vec<Vec4>>> = parking_lot::Mutex::new(Vec::new());
/// Memory with old colours in it, of any length up to `n`; empty if there is none to spare.
fn used(n: usize) -> Vec<Vec4> {
	if n < LARGE {
		return Vec::new();
	}
	let mut s = SPARE.lock();
	let Some(i) = s.iter().position(|v| v.capacity() >= n && v.capacity() / 4 <= n) else { return Vec::new() };
	let mut v = s.swap_remove(i);
	drop(s);
	v.truncate(n);
	v
}
fn blank(n: usize) -> Vec<Vec4> {
	let mut v = used(n);
	if v.is_empty() {
		return vec![Vec4::ZERO; n];
	}
	v.par_chunks_mut(LARGE).for_each(|c| c.fill(Vec4::ZERO));
	v.resize(n, Vec4::ZERO);
	v
}
impl Drop for Pix {
	fn drop(&mut self) {
		if self.px.capacity() >= LARGE {
			let v = std::mem::take(&mut self.px);
			let mut s = SPARE.lock();
			// at most 256 MB stay
			if s.iter().map(|v| v.capacity()).sum::<usize>() + v.capacity() <= 1 << 24 {
				s.push(v);
			}
		}
	}
}
impl Pix {
	pub fn new(at: Rect) -> Pix {
		Pix { at, px: blank(at.w() * at.h()) }
	}
	/// Another picture of the same place, made from the colours of this one.
	pub fn map(&self, f: impl Fn(Vec4) -> Vec4 + Sync) -> Pix {
		let mut o = Pix { at: self.at, px: used(self.px.len()) };
		if o.px.len() != self.px.len() {
			o.px.clear();
			o.px.resize(self.px.len(), Vec4::ZERO);
		}
		o.px.par_chunks_mut(1 << 14).zip(self.px.par_chunks(1 << 14)).for_each(|(o, p)| o.iter_mut().zip(p).for_each(|(o, p)| *o = f(*p)));
		o
	}
	pub fn get(&self, x: i32, y: i32) -> Vec4 {
		let r = &self.at;
		if x < r.x0 || y < r.y0 || x >= r.x1 || y >= r.y1 { Vec4::ZERO } else { self.px[(y - r.y0) as usize * r.w() + (x - r.x0) as usize] }
	}
	/// The part inside a region.
	pub fn crop(self, r: &Rect) -> Pix {
		let at = self.at.and(r);
		if at == self.at {
			return self;
		}
		if at.empty() {
			return Pix::new(Rect::new(0, 0, 0, 0));
		}
		let (a, b) = ((at.x0 - self.at.x0) as usize, (at.x1 - self.at.x0) as usize);
		Pix { at, px: (at.y0..at.y1).flat_map(|y| self.row(y)[a..b].iter().copied()).collect() }
	}
	pub fn row(&self, y: i32) -> &[Vec4] {
		let w = self.at.w();
		let i = (y - self.at.y0) as usize * w;
		&self.px[i..i + w]
	}
	/// Between pixels; `p` in pixels, whole numbers are pixel corners.
	pub fn sample(&self, p: Vec2) -> Vec4 {
		let q = p - 0.5;
		let f = q.floor();
		let (x, y, t) = (f.x as i32, f.y as i32, q - f);
		let a = self.get(x, y).lerp(self.get(x + 1, y), t.x);
		a.lerp(self.get(x, y + 1).lerp(self.get(x + 1, y + 1), t.x), t.y)
	}
}

/// A point of a line that is painted by distance: for soft edges and colours that change along the way.
#[derive(Clone, Copy, Debug)]
pub struct Bead {
	pub p: Vec2,
	pub r: f32,
	/// screen depth
	pub z: f32,
	/// premultiplied
	pub c: Vec4,
}
#[derive(Clone, Copy, Debug)]
pub enum Form {
	/// closed outlines
	Area { edges: (u32, u32), rule: FillRule, bins: u32 },
	Beads { list: (u32, u32), closed: bool, hardness: f32, flat_start: bool, flat_end: bool },
}
#[derive(Clone, Debug)]
pub struct Item {
	pub at: Rect,
	pub form: Form,
	pub ink: Ink,
	/// screen depth = x·X + y·Y + z; only when it has to be compared with what is there
	pub depth: Option<Vec3>,
}
const NO_BINS: u32 = u32::MAX;

/// Items with their edges in one place.
#[derive(Default)]
pub struct Chunk {
	pub edges: Vec<[f32; 4]>,
	pub beads: Vec<Bead>,
	bins: Vec<u32>,
	pub items: Vec<Item>,
}
impl Chunk {
	/// Close an area item: everything in `edges` from `first` on. Tall ones are sorted into bands.
	pub fn area(&mut self, first: usize, at: Rect, clip: &Rect, rule: FillRule, ink: Ink, depth: Option<Vec3>) {
		let n = self.edges.len();
		let at = at.and(clip);
		if n == first || at.empty() {
			self.edges.truncate(first);
			return;
		}
		let (b0, b1) = (at.y0.div_euclid(BAND), (at.y1 - 1).div_euclid(BAND));
		let mut bins = NO_BINS;
		if n - first > 64 && b1 > b0 {
			bins = self.bins.len() as u32;
			let k = (b1 - b0 + 1) as usize;
			let reach = |e: &[f32; 4]| {
				let (lo, hi) = if e[1] < e[3] { (e[1], e[3]) } else { (e[3], e[1]) };
				let f = |y: f32| ((y.clamp(at.y0 as f32 - 1.0, at.y1 as f32 + 1.0) as i32).div_euclid(BAND)).clamp(b0, b1);
				if hi < at.y0 as f32 || lo > at.y1 as f32 || e[1] == e[3] { None } else { Some(((f(lo - 1e-3) - b0) as usize, (f(hi + 1e-3) - b0) as usize)) }
			};
			let mut count = vec![0u32; k + 1];
			for e in &self.edges[first..] {
				if let Some((a, b)) = reach(e) {
					(a..=b).for_each(|i| count[i + 1] += 1);
				}
			}
			for i in 0..k {
				count[i + 1] += count[i];
			}
			let mut to = count.clone();
			let mut sorted = vec![[0f32; 4]; count[k] as usize];
			for e in &self.edges[first..] {
				if let Some((a, b)) = reach(e) {
					for i in a..=b {
						sorted[to[i] as usize] = *e;
						to[i] += 1;
					}
				}
			}
			self.edges.truncate(first);
			self.edges.extend_from_slice(&sorted);
			self.bins.extend(count.iter().map(|c| c + first as u32));
		}
		let form = Form::Area { edges: (first as u32, self.edges.len() as u32), rule, bins };
		self.items.push(Item { at, form, ink, depth });
	}
	fn edges_in(&self, i: &Item, band: i32) -> &[[f32; 4]] {
		let Form::Area { edges, bins, .. } = i.form else { return &[] };
		if bins == NO_BINS {
			return &self.edges[edges.0 as usize..edges.1 as usize];
		}
		let k = bins as usize + (band - i.at.y0.div_euclid(BAND)) as usize;
		&self.edges[self.bins[k] as usize..self.bins[k + 1] as usize]
	}
}

pub enum Node {
	Shapes(Vec<Chunk>),
	Group(Group),
	Picture(Placed),
}
pub struct Group {
	pub nodes: Vec<Node>,
	pub opacity: f32,
	pub blend: BlendMode,
	/// shows only where these are opaque
	pub masks: Vec<Mask>,
	pub at: Rect,
}
#[derive(Clone)]
pub struct Mask {
	pub pix: Arc<Pix>,
	pub invert: bool,
	pub luma: bool,
}
/// Something painted before, after its effects.
pub struct Placed {
	pub pix: Arc<Pix>,
	pub opacity: f32,
	pub blend: BlendMode,
	pub masks: Vec<Mask>,
	pub depth: Option<Vec3>,
}
impl Node {
	pub fn bounds(&self) -> Rect {
		match self {
			Node::Shapes(c) => c.iter().flat_map(|c| &c.items).fold(Rect::NONE, |r, i| r.or(&i.at)),
			Node::Group(g) => g.at,
			Node::Picture(p) => p.pix.at,
		}
	}
}
pub fn bounds(n: &[Node]) -> Rect {
	n.iter().fold(Rect::NONE, |r, n| r.or(&n.bounds()))
}
fn mask_at(m: &[Mask], x: i32, y: i32) -> f32 {
	m.iter().fold(1.0, |v, m| {
		let c = m.pix.get(x, y);
		let a = if m.luma { c.x * 0.2126 + c.y * 0.7152 + c.z * 0.0722 } else { c.w };
		v * if m.invert { 1.0 - a.min(1.0) } else { a.min(1.0) }
	})
}

/// Depth of what is behind, for the whole picture: 1 near, 0 far.
#[derive(Clone, Copy)]
pub struct Behind<'a> {
	pub w: usize,
	pub h: usize,
	pub z: &'a [f32],
}
impl Behind<'_> {
	/// Share of a pixel where something at depth `z` can be seen; the neighbours smooth the border.
	fn seen(&self, x: i32, y: i32, z: f32) -> f32 {
		let at = |x: i32, y: i32| {
			let i = y.clamp(0, self.h as i32 - 1) as usize * self.w + x.clamp(0, self.w as i32 - 1) as usize;
			// a drawing that lies on a surface wins
			(z * 1.0002 + 1e-7 >= self.z[i]) as u8 as f32
		};
		at(x, y) * 0.5 + (at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1)) * 0.125
	}
}

struct Scratch {
	cover: Cover,
	/// best coverage and colour of the beads so far
	best: Vec<(f32, Vec4)>,
	bufs: Vec<Vec<Vec4>>,
}
/// Where a band lies in the picture.
#[derive(Clone, Copy)]
struct Band<'a> {
	region: Rect,
	y0: i32,
	y1: i32,
	behind: Option<Behind<'a>>,
}

/// Paint over what is in `out`, which covers `region`.
pub fn paint(nodes: &[Node], region: Rect, behind: Option<Behind>, out: &mut [Vec4]) {
	let w = region.w();
	if region.empty() || nodes.is_empty() {
		return;
	}
	debug_assert_eq!(out.len(), w * region.h());
	// bands start at multiples of BAND, wherever the region does
	let first = region.y0.div_euclid(BAND);
	let mut parts = Vec::new();
	let mut rest = out;
	let mut b = first;
	while b * BAND < region.y1 {
		let (y0, y1) = ((b * BAND).max(region.y0), ((b + 1) * BAND).min(region.y1));
		let (now, next) = rest.split_at_mut(w * (y1 - y0) as usize);
		parts.push((b, Band { region, y0, y1, behind }, now));
		rest = next;
		b += 1;
	}
	let init = || Scratch { cover: Cover::new(w, BAND as usize), best: Vec::new(), bufs: Vec::new() };
	if parts.len() == 1 {
		let mut s = init();
		parts.into_iter().for_each(|(b, band, dst)| draw(nodes, b, &band, dst, &mut s));
		return;
	}
	parts.into_par_iter().for_each_init(init, |s, (b, band, dst)| draw(nodes, b, &band, dst, s));
}
/// Paint a list into a picture of its own, as large as it has to be within `limit`.
pub fn paint_alone(nodes: &[Node], limit: Rect, behind: Option<Behind>) -> Pix {
	let at = bounds(nodes).and(&limit);
	let mut p = Pix::new(if at.empty() { Rect::new(0, 0, 0, 0) } else { at });
	paint(nodes, p.at, behind, &mut p.px);
	p
}

fn draw(nodes: &[Node], b: i32, band: &Band, dst: &mut [Vec4], s: &mut Scratch) {
	let w = band.region.w();
	let view = Rect { y0: band.y0, y1: band.y1, ..band.region };
	for n in nodes {
		match n {
			Node::Shapes(chunks) => {
				for c in chunks {
					for i in &c.items {
						let at = i.at.and(&view);
						if !at.empty() {
							shape(c, i, b, band, at, dst, s);
						}
					}
				}
			}
			Node::Group(g) => {
				let at = g.at.and(&view);
				if at.empty() || g.opacity <= 0.0 {
					continue;
				}
				let mut buf = s.bufs.pop().unwrap_or_default();
				if buf.len() < dst.len() {
					buf.resize(dst.len(), Vec4::ZERO);
				}
				// nothing in the group lies outside its box, so what is there from earlier does not matter
				for y in at.y0..at.y1 {
					let o = (y - band.y0) as usize * w + (at.x0 - band.region.x0) as usize;
					buf[o..o + at.w()].fill(Vec4::ZERO);
				}
				draw(&g.nodes, b, band, &mut buf[..dst.len()], s);
				for y in at.y0..at.y1 {
					let o = (y - band.y0) as usize * w;
					let (x0, x1) = ((at.x0 - band.region.x0) as usize, (at.x1 - band.region.x0) as usize);
					for (x, (d, c)) in dst[o + x0..o + x1].iter_mut().zip(&buf[o + x0..o + x1]).enumerate() {
						if c.w > 0.0 {
							let k = g.opacity * if g.masks.is_empty() { 1.0 } else { mask_at(&g.masks, at.x0 + x as i32, y) };
							*d = blend(g.blend, *d, *c * k);
						}
					}
				}
				s.bufs.push(buf);
			}
			Node::Picture(p) => {
				let at = p.pix.at.and(&view);
				if at.empty() {
					continue;
				}
				for y in at.y0..at.y1 {
					let o = (y - band.y0) as usize * w + (at.x0 - band.region.x0) as usize;
					let src = &p.pix.row(y)[(at.x0 - p.pix.at.x0) as usize..];
					for (x, (d, c)) in dst[o..o + at.w()].iter_mut().zip(src).enumerate() {
						if *c == Vec4::ZERO {
							continue;
						}
						let px = at.x0 + x as i32;
						let mut k = p.opacity * if p.masks.is_empty() { 1.0 } else { mask_at(&p.masks, px, y) };
						if let (Some(z), Some(b)) = (p.depth, band.behind) {
							k *= b.seen(px, y, z.dot(Vec3::new(px as f32 + 0.5, y as f32 + 0.5, 1.0)));
						}
						*d = blend(p.blend, *d, *c * k);
					}
				}
			}
		}
	}
}

fn shape(c: &Chunk, i: &Item, b: i32, band: &Band, at: Rect, dst: &mut [Vec4], s: &mut Scratch) {
	let w = band.region.w();
	let origin = Vec2::new(band.region.x0 as f32, band.y0 as f32);
	match i.form {
		Form::Area { rule, .. } => {
			for e in c.edges_in(i, b) {
				s.cover.edge(e[0] - origin.x, e[1] - origin.y, e[2] - origin.x, e[3] - origin.y);
			}
			let rows = (at.y0 - band.y0) as usize..(at.y1 - band.y0) as usize;
			let test = i.depth.zip(band.behind);
			match (&i.ink, test) {
				(Ink::Solid(col), None) => {
					let col = *col;
					let solid = col.w >= 1.0;
					s.cover.sweep(rows.start, rows.end, rule, |y, x, n, span| {
						let row = &mut dst[y * w + x..y * w + x + n];
						match span {
							Span::Each(c) => row.iter_mut().zip(c).for_each(|(d, c)| *d = over(*d, col * *c)),
							Span::Same(1.0) if solid => row.fill(col),
							Span::Same(c) => {
								let k = col * c;
								row.iter_mut().for_each(|d| *d = over(*d, k));
							}
						}
					});
				}
				(ink, test) => s.cover.sweep(rows.start, rows.end, rule, |y, x, n, span| {
					let py = band.y0 + y as i32;
					let mut done = 0;
					while done < n {
						let m = (n - done).min(BLOCK);
						let px = band.region.x0 + (x + done) as i32;
						let mut cov = match &span {
							Span::Each(c) => **c,
							Span::Same(c) => [*c; BLOCK],
						};
						if let Some((z, b)) = test {
							let mut zz = z.dot(Vec3::new(px as f32 + 0.5, py as f32 + 0.5, 1.0));
							for (k, c) in cov[..m].iter_mut().enumerate() {
								if *c > 0.0 {
									*c *= b.seen(px + k as i32, py, zz);
								}
								zz += z.x;
							}
						}
						let mut col = [Vec4::ZERO; BLOCK];
						ink.fill(px, py, &mut col[..m]);
						for (d, (c, k)) in dst[y * w + x + done..y * w + x + done + m].iter_mut().zip(col.iter().zip(&cov)) {
							*d = over(*d, *c * *k);
						}
						done += m;
					}
				}),
			}
		}
		Form::Beads { list, closed, hardness, flat_start, flat_end } => {
			let v = &c.beads[list.0 as usize..list.1 as usize];
			beads(v, closed, hardness, (flat_start, flat_end), i.depth.is_some(), band, at, dst, s);
		}
	}
}

/// Share of a pixel `d` away from the middle of a line with half width `r`.
#[inline(always)]
fn hard(d: f32, r: f32) -> f32 {
	((d + 0.5).min(r) - (d - 0.5).max(-r)).clamp(0.0, 1.0)
}
#[inline(always)]
fn profile(d: f32, r: f32, soft: f32) -> f32 {
	let e = r * soft;
	if e <= 1.0 {
		return hard(d, r);
	}
	let t = ((r - d) / e).clamp(0.0, 1.0);
	t * t * (3.0 - 2.0 * t)
}
/// The strongest segment wins in every pixel, so a see-through line does not darken where it crosses itself.
fn beads(v: &[Bead], closed: bool, hardness: f32, flat: (bool, bool), test: bool, band: &Band, at: Rect, dst: &mut [Vec4], s: &mut Scratch) {
	let w = band.region.w();
	let bw = at.w();
	s.best.clear();
	s.best.resize(bw * at.h(), (0.0, Vec4::ZERO));
	let soft = 1.0 - hardness.clamp(0.0, 1.0);
	let n = v.len();
	let segs = if n == 1 { 1 } else if closed { n } else { n - 1 };
	let behind = band.behind.filter(|_| test);
	for k in 0..segs {
		let (a, b) = (&v[k], &v[(k + 1) % n]);
		let reach = a.r.max(b.r) + 1.0;
		let (lo, hi) = (a.p.y.min(b.p.y) - reach, a.p.y.max(b.p.y) + reach);
		if hi < at.y0 as f32 || lo > at.y1 as f32 {
			continue;
		}
		let d = b.p - a.p;
		let l2 = d.length_squared();
		let inv = if l2 > 1e-12 { 1.0 / l2 } else { 0.0 };
		let len = l2.sqrt();
		let (cut_a, cut_b) = (flat.0 && !closed && k == 0 && n > 1, flat.1 && !closed && k + 1 == segs && n > 1);
		let same = a.c == b.c;
		for y in (lo.floor() as i32).max(at.y0)..(hi.ceil() as i32 + 1).min(at.y1) {
			// the part of the row that the line can reach
			let cy = y as f32 + 0.5;
			let (mut x0, mut x1) = (a.p.x.min(b.p.x) - reach, a.p.x.max(b.p.x) + reach);
			if d.y.abs() > 1e-3 * len {
				let mid = a.p.x + (cy - a.p.y) * d.x / d.y;
				let half = reach * len / d.y.abs();
				(x0, x1) = (x0.max(mid - half), x1.min(mid + half));
			}
			let (i0, i1) = ((x0.max(-1e8).floor() as i32).max(at.x0), (x1.min(1e8).ceil() as i32 + 1).min(at.x1));
			let row = (y - at.y0) as usize * bw;
			for x in i0..i1 {
				let p = Vec2::new(x as f32 + 0.5, cy) - a.p;
				let u = p.dot(d) * inv;
				let t = u.clamp(0.0, 1.0);
				let dist = (p - d * t).length();
				let r = a.r + (b.r - a.r) * t;
				let mut c = profile(dist, r, soft);
				if cut_a {
					c *= (u * len + 0.5).clamp(0.0, 1.0);
				}
				if cut_b {
					c *= ((1.0 - u) * len + 0.5).clamp(0.0, 1.0);
				}
				if c <= 0.0 {
					continue;
				}
				let col = if same { a.c } else { a.c.lerp(b.c, t) };
				let k = c * col.w;
				let best = &mut s.best[row + (x - at.x0) as usize];
				if k > best.0 {
					let seen = behind.map_or(1.0, |b2| b2.seen(x, y, a.z + (b.z - a.z) * t));
					if k * seen > best.0 {
						*best = (k * seen, col * (c * seen));
					}
				}
			}
		}
	}
	for y in at.y0..at.y1 {
		let o = (y - band.y0) as usize * w + (at.x0 - band.region.x0) as usize;
		let row = (y - at.y0) as usize * bw;
		for (d, b) in dst[o..o + bw].iter_mut().zip(&s.best[row..row + bw]) {
			if b.0 > 0.0 {
				*d = over(*d, b.1);
			}
		}
	}
}
