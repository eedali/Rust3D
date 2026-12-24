//! From painted layers to the images a material shows. Only squares are mixed anew in which something changed; what
//! changed is found by comparing the layers with those the images were made from.
use super::canvas::{over, thick, thin};
use super::pixels::{AREA, Format, pack, update};
use super::texels::SIDE;
use crate::stroke::encode;
use glam::{Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_2d::raster::blend;
use r3d_core::*;
use r3d_nodes::tex::image::{Edge, Filter, Picture};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

/// The map made from the heights.
pub const NORMAL: &str = "normal";

#[derive(Default, Clone)]
struct Dirty {
	all: bool,
	keys: FxHashSet<u32>,
}
impl Dirty {
	fn is_empty(&self) -> bool {
		!self.all && self.keys.is_empty()
	}
}
fn tiles_differ(a: Option<&Tiles>, b: Option<&Tiles>, out: &mut Dirty) {
	let none = Tiles::default();
	let (a, b) = (&a.unwrap_or(&none).0, &b.unwrap_or(&none).0);
	out.keys.extend(a.iter().filter(|(k, t)| b.get(k).is_none_or(|o| !o.same(t))).map(|x| x.0));
	out.keys.extend(b.keys().filter(|k| !a.contains_key(k)));
}
/// Squares in which a layer does something to a map.
fn touched(p: &PaintSet, l: &PaintLayer, map: &str, out: &mut Dirty, depth: u32) {
	if l.kind == LayerKind::Group {
		if depth < 8 {
			p.layers.iter().filter(|k| k.group == l.name).for_each(|k| touched(p, k, map, out, depth + 1));
		}
		return;
	}
	if let Some(m) = l.maps.iter().find(|m| m.name == map && m.on) {
		if l.kind == LayerKind::Fill { out.all = true } else { out.keys.extend(m.tiles.0.keys()) }
	}
}
fn differs(new: &PaintSet, old: Option<&PaintSet>) -> Vec<Dirty> {
	let mut out = vec![Dirty::default(); new.maps.len()];
	let Some(old) = old.filter(|o| (o.width, o.height) == (new.width, new.height) && o.maps == new.maps) else {
		out.iter_mut().for_each(|d| d.all = true);
		return out;
	};
	let same = |a: &PaintLayer, b: &PaintLayer| a.name == b.name && a.kind == b.kind;
	let first = new.layers.iter().zip(&old.layers).take_while(|(a, b)| same(a, b)).count();
	let last = new.layers[first..].iter().rev().zip(old.layers[first..].iter().rev()).take_while(|(a, b)| same(a, b)).count();
	let (n, o) = (new.layers.len(), old.layers.len());
	for (i, m) in new.maps.iter().enumerate() {
		let d = &mut out[i];
		if m.name == NORMAL {
			d.all = new.depth != old.depth;
			continue;
		}
		for l in &new.layers[first..n - last] {
			touched(new, l, &m.name, d, 0);
		}
		for l in &old.layers[first..o - last] {
			touched(old, l, &m.name, d, 0);
		}
		for (a, b) in new.layers[..first].iter().zip(&old.layers).chain(new.layers[n - last..].iter().zip(&old.layers[o - last..])) {
			let key = |l: &PaintLayer| (l.visible, l.opacity, l.blend, l.masked, l.mask_value, l.scale, l.material);
			let (ma, mb) = (a.maps.iter().find(|x| x.name == m.name), b.maps.iter().find(|x| x.name == m.name));
			let own = |x: Option<&LayerMap>| x.map(|x| (x.on, x.value, x.opacity, x.image));
			if key(a) != key(b) || a.group != b.group || own(ma) != own(mb) {
				touched(new, a, &m.name, d, 0);
				touched(old, b, &m.name, d, 0);
				continue;
			}
			tiles_differ(ma.map(|x| &x.tiles), mb.map(|x| &x.tiles), d);
			if a.masked && (a.kind == LayerKind::Group || ma.is_some_and(|x| x.on)) {
				tiles_differ(Some(&a.mask), Some(&b.mask), d);
			}
		}
	}
	out
}

/// Everything needed to mix the squares of one map.
struct Stack<'a> {
	set: &'a PaintSet,
	map: &'a str,
	color: bool,
	pictures: FxHashMap<Id<Image>, Picture>,
}
impl Stack<'_> {
	/// Premultiplied, transparent where there is nothing; None when that is everywhere.
	fn group(&self, group: Option<&str>, cx: usize, cy: usize, depth: u32) -> Option<Vec<Vec4>> {
		let key = Tiles::key(cx as u32, cy as u32);
		let mut acc: Option<Vec<Vec4>> = None;
		let is_group = |n: &str| self.set.layers.iter().any(|l| l.kind == LayerKind::Group && l.name == n);
		for l in self.set.layers.iter().filter(|l| l.visible && l.opacity > 0.0) {
			let inside = if l.group.is_empty() || !is_group(&l.group) { None } else { Some(l.group.as_str()) };
			if inside != group {
				continue;
			}
			let map = l.maps.iter().find(|m| m.name == self.map && m.on);
			let mut k = l.opacity;
			let mut px: Vec<Vec4> = match l.kind {
				LayerKind::Group => match (depth < 8).then(|| self.group(Some(&l.name), cx, cy, depth + 1)).flatten() {
					Some(p) => p,
					None => continue,
				},
				_ => {
					let Some(m) = map.filter(|m| m.opacity > 0.0) else { continue };
					k *= m.opacity;
					let f = if self.color { Format::Color } else { Format::Number };
					match (m.tiles.0.get(&key), l.kind) {
						(Some(t), _) => (0..AREA).map(|i| thick(f.read(t, i))).collect(),
						(None, LayerKind::Paint) => continue,
						_ => match self.pictures.get(&m.image) {
							Some(p) => {
								let size = Vec2::new(self.set.width as f32, self.set.height as f32);
								(0..AREA)
									.map(|i| {
										let q = Vec2::new((cx * SIDE + i % SIDE) as f32 + 0.5, (cy * SIDE + i / SIDE) as f32 + 0.5) / size;
										let c = p.at(Vec2::new(q.x, 1.0 - q.y) / l.scale.max(1e-3), Filter::Linear, Edge::Repeat);
										thick(if self.color { encode(c) } else { c.xyz().dot(Vec3::new(0.2126, 0.7152, 0.0722)) * Vec3::ONE.extend(0.0) + c.w * Vec4::W })
									})
									.collect()
							}
							None => {
								let c = if self.color { encode(m.value) } else { Vec3::splat(m.value.x).extend(1.0) };
								vec![thick(c); AREA]
							}
						},
					}
				}
			};
			if l.masked {
				match l.mask.0.get(&key) {
					Some(t) => px.iter_mut().zip(t.iter()).for_each(|(p, m)| *p *= *m as f32 / 255.0 * k),
					None => k *= l.mask_value,
				}
				if l.mask.0.contains_key(&key) {
					k = 1.0;
				}
			}
			if k <= 0.0 {
				continue;
			}
			if k < 1.0 {
				px.iter_mut().for_each(|p| *p *= k);
			}
			match &mut acc {
				None => acc = Some(px),
				Some(a) => a.iter_mut().zip(&px).for_each(|(a, s)| *a = if s.w >= 1.0 && l.blend == BlendMode::Normal { *s } else { blend::blend(l.blend, *a, *s) }),
			}
		}
		acc
	}
	/// Straight and opaque, over what the map is where nothing was painted.
	fn square(&self, cx: usize, cy: usize, empty: Vec4) -> Vec<Vec4> {
		match self.group(None, cx, cy, 0) {
			Some(a) => a.into_iter().map(|p| if p.w >= 1.0 { p } else { over(empty, thin(p).xyz(), p.w, BlendMode::Normal, false) }).collect(),
			None => vec![empty; AREA],
		}
	}
}
/// Bring the images of a material up to date with its layers.
pub fn refresh(doc: &mut Document, mat: Id<Material>) {
	let Some(p) = doc.materials.get(mat).map(|m| &m.paint).filter(|p| !p.is_empty() && p.width > 0 && p.height > 0) else { return };
	let mut dirty = differs(p, p.made.as_deref());
	let (w, h) = (p.width as usize, p.height as usize);
	// an image somebody else changed the size of, or that has no pixels yet
	for (d, m) in dirty.iter_mut().zip(&p.maps) {
		let fits = doc.images.get(m.image).is_some_and(|i| i.width as usize == w && i.height as usize == h && matches!(&i.pixels, Pixels::U8(b) if b.len() == w * h * 4));
		d.all |= !fits;
	}
	let (cols, rows) = (w.div_ceil(SIDE), h.div_ceil(SIDE));
	// slopes look at the pixels beside them
	if let (Some(n), Some(k)) = (p.maps.iter().position(|m| m.name == NORMAL), p.maps.iter().position(|m| m.name == "height")) {
		let from = dirty[k].clone();
		dirty[n].all |= from.all;
		for q in from.keys {
			let (x, y) = ((q & 0xffff) as i64, (q >> 16) as i64);
			for (i, j) in (-1..=1).flat_map(|i| (-1..=1).map(move |j| (x + i, y + j))) {
				if i >= 0 && j >= 0 && i < cols as i64 && j < rows as i64 {
					dirty[n].keys.insert(Tiles::key(i as u32, j as u32));
				}
			}
		}
	}
	if p.made.is_some() && dirty.iter().all(Dirty::is_empty) {
		return;
	}
	let set = p.clone();
	let find = |name: &str| {
		let kind = map_kind(name).unwrap();
		let pictures = set.layers.iter().filter(|l| l.kind == LayerKind::Fill).flat_map(|l| &l.maps).filter(|x| x.name == name && x.image != Id::NONE).filter_map(|x| Some((x.image, doc.images.get(x.image).and_then(Picture::new)?))).collect();
		(if kind.color { encode(kind.empty) } else { kind.empty }, pictures)
	};
	let stacks: Vec<(Vec4, Stack)> = set.maps.iter().map(|m| { let name = if m.name == NORMAL { "height" } else { &m.name }; let (empty, pictures) = find(name); (empty, Stack { set: &set, map: name, color: map_kind(name).unwrap().color, pictures }) }).collect();
	let all = |d: &Dirty| -> Vec<(usize, usize)> { if d.all { (0..cols * rows).map(|k| (k % cols, k / cols)).collect() } else { let mut l: Vec<_> = d.keys.iter().map(|k| ((k & 0xffff) as usize, (k >> 16) as usize)).filter(|k| k.0 < cols && k.1 < rows).collect(); l.sort_unstable(); l } };
	let normal = set.maps.iter().zip(&dirty).position(|(m, d)| m.name == NORMAL && !d.is_empty());
	// every square of every map, and the heights that slopes need, in one go: waiting for threads takes longer than the work
	let mut work: Vec<(usize, (usize, usize), bool)> = Vec::new();
	for (i, d) in dirty.iter().enumerate().filter(|(i, _)| Some(*i) != normal) {
		work.extend(all(d).into_iter().map(|k| (i, k, false)));
	}
	let sloped = normal.map(|n| all(&dirty[n])).unwrap_or_default();
	if let Some(n) = normal {
		let mut need: FxHashSet<(usize, usize)> = FxHashSet::default();
		sloped.iter().for_each(|(x, y)| need.extend([(*x, *y), (x.saturating_sub(1), *y), (*x, y.saturating_sub(1)), ((x + 1).min(cols - 1), *y), (*x, (y + 1).min(rows - 1))]));
		// (those of the height map are worked out once)
		let height = set.maps.iter().position(|m| m.name == "height");
		work.iter_mut().filter(|w| Some(w.0) == height).for_each(|w| w.2 = need.remove(&w.1));
		work.extend(need.into_iter().map(|k| (n, k, true)));
	}
	let done: Vec<(Option<Vec<u8>>, Option<Vec<f32>>)> = work
		.par_iter()
		.map(|(i, k, tall)| {
			let v = stacks[*i].1.square(k.0, k.1, stacks[*i].0);
			((Some(*i) != normal).then(|| pack(Format::Color, &v)), tall.then(|| v.iter().map(|v| v.x).collect()))
		})
		.collect();
	let mut made: Vec<Vec<(usize, Vec<u8>)>> = vec![Vec::new(); set.maps.len()];
	let mut tall: FxHashMap<(usize, usize), Vec<f32>> = FxHashMap::default();
	for ((i, k, _), (px, h)) in work.into_iter().zip(done) {
		made[i].extend(px.map(|b| (k.0 + k.1 * cols, b)));
		tall.extend(h.map(|h| (k, h)));
	}
	if let Some(n) = normal {
		made[n] = sloped.par_iter().map(|&(cx, cy)| (cx + cy * cols, slopes(&tall, (cx, cy), (w, h), set.depth))).collect();
	}
	let fresh: Vec<(Id<Image>, Pixels)> = set
		.maps
		.par_iter()
		.zip(&made)
		.filter(|(_, l)| !l.is_empty())
		.filter_map(|(m, l)| {
			let i = doc.images.get(m.image)?;
			let fits = i.width as usize == w && i.height as usize == h && matches!(&i.pixels, Pixels::U8(b) if b.len() == w * h * 4);
			Some((m.image, if fits { update(&i.pixels, w, h, l) } else { update(&Pixels::U8(vec![0; w * h * 4].into()), w, h, l) }))
		})
		.collect();
	for (id, px) in fresh {
		let Some(i) = doc.images.get_mut(id) else { continue };
		(i.width, i.height, i.pixels) = (w as i32, h as i32, px);
		(i.dirty, i.packed) = (true, true);
	}
	let made = Arc::new(PaintSet { made: None, ..set });
	doc.materials.get_mut(mat).unwrap().paint.made = Some(made);
}
/// A normal map (green up) from heights. At 1024 pixels, a step from black to white is `depth` x 4 pixels high.
fn slopes(tall: &FxHashMap<(usize, usize), Vec<f32>>, (cx, cy): (usize, usize), (w, h): (usize, usize), depth: f32) -> Vec<u8> {
	const N: usize = SIDE + 2;
	// the square with one pixel of its neighbours all round; at the edge of the picture its own once more
	let mut t = vec![0.5f32; N * N];
	for (dx, dy) in [(1i64, 1i64), (0, 1), (2, 1), (1, 0), (1, 2)] {
		let (qx, qy) = (cx as i64 + dx - 1, cy as i64 + dy - 1);
		let Some(q) = (qx >= 0 && qy >= 0).then(|| tall.get(&(qx as usize, qy as usize))).flatten() else { continue };
		match (dx, dy) {
			(1, 1) => (0..SIDE).for_each(|y| t[(y + 1) * N + 1..][..SIDE].copy_from_slice(&q[y * SIDE..][..SIDE])),
			(0, 1) => (0..SIDE).for_each(|y| t[(y + 1) * N] = q[y * SIDE + SIDE - 1]),
			(2, 1) => (0..SIDE).for_each(|y| t[(y + 1) * N + SIDE + 1] = q[y * SIDE]),
			(1, 0) => t[1..][..SIDE].copy_from_slice(&q[(SIDE - 1) * SIDE..]),
			_ => t[(SIDE + 1) * N + 1..][..SIDE].copy_from_slice(&q[..SIDE]),
		}
	}
	let k = depth * w as f32 / 256.0;
	let mut b = vec![0; AREA * 4];
	for (j, row) in b.as_chunks_mut::<{ SIDE * 4 }>().0.iter_mut().enumerate().take(h - cy * SIDE) {
		let y = cy * SIDE + j;
		let (u, d) = ((y > 0) as usize, (y + 1 < h) as usize);
		for (i, out) in row.as_chunks_mut::<4>().0.iter_mut().enumerate().take(w - cx * SIDE) {
			let x = cx * SIDE + i;
			let (l, r) = ((x > 0) as usize, (x + 1 < w) as usize);
			let at = (j + 1) * N + i + 1;
			let dx = (t[at + r] - t[at - l]) / (l + r).max(1) as f32;
			let dy = (t[at - u * N] - t[at + d * N]) / (u + d).max(1) as f32;
			let n = Vec3::new(-dx * k, -dy * k, 1.0).normalize() * 0.5 + 0.5;
			Format::Color.write(out, 0, n.extend(1.0));
		}
	}
	b
}
/// After every command: properties of layers may have changed.
pub fn follow(doc: &mut Document) {
	let l: Vec<Id<Material>> = doc.materials.iter().filter(|m| !m.1.paint.is_empty()).map(|m| m.0).collect();
	l.into_iter().for_each(|m| refresh(doc, m));
}
/// All layers as one: the maps of a set as squares, for merging and export.
pub fn flatten(doc: &Document, set: &PaintSet, which: &[usize], map: &str) -> Tiles {
	let Some(kind) = map_kind(map) else { return Tiles::default() };
	let part = PaintSet { layers: which.iter().map(|i| set.layers[*i].clone()).collect(), made: None, ..set.clone() };
	let pictures = part.layers.iter().flat_map(|l| &l.maps).filter(|x| x.name == map && x.image != Id::NONE).filter_map(|x| Some((x.image, doc.images.get(x.image).and_then(Picture::new)?))).collect();
	let st = Stack { set: &part, map, color: kind.color, pictures };
	let (cols, rows) = ((set.width as usize).div_ceil(SIDE), (set.height as usize).div_ceil(SIDE));
	let f = if kind.color { Format::Color } else { Format::Number };
	Tiles((0..cols * rows).into_par_iter().filter_map(|k| Some((Tiles::key((k % cols) as u32, (k / cols) as u32), Buf::from(pack(f, &st.group(None, k % cols, k / cols, 0)?.into_iter().map(thin).collect::<Vec<_>>())))) ).collect::<Vec<_>>().into_iter().collect())
}
