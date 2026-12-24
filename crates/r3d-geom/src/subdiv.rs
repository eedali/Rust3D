//! Catmull-Clark subdivision surfaces on polygon meshes (Catmull & Clark 1978) with semi-sharp creases (DeRose, Kass &
//! Truong 1998) and limit positions (Halstead, Kass & DeRose 1993). All child indices follow from the parent's by
//! arithmetic: old vertices, then one per edge, then one per face; a quad per corner. So levels are made in parallel.
use crate::topo::{NIL, gather};
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Attribute, Domain, Mesh, attr};
use rayon::prelude::*;
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum UvSmooth {
	/// straight interpolation
	None,
	/// smooth inside, borders of islands keep their corners
	PreserveCorners,
	/// smooth inside, borders stay where they are
	#[default]
	PreserveBoundaries,
	/// borders are smoothed as curves
	All,
}
#[derive(Clone, Copy, Debug)]
pub struct Options {
	/// Catmull-Clark, or only cut the faces
	pub smooth: bool,
	pub uv: UvSmooth,
	pub creases: bool,
	/// keep the corners of open sheets
	pub keep_corners: bool,
	/// put the vertices where endless subdivision would bring them
	pub limit: bool,
}
impl Default for Options {
	fn default() -> Self {
		Options { smooth: true, uv: UvSmooth::PreserveBoundaries, creases: true, keep_corners: false, limit: false }
	}
}

const HARD: f32 = 1e9;
/// Crease 0..1 to sharpness in levels; the square gives fine control at the soft end, 1 stays sharp for ever.
pub fn sharpness(c: f32) -> f32 {
	if c >= 1.0 { HARD } else { c.max(0.0).powi(2) * 10.0 }
}
fn crease(s: f32) -> f32 {
	if s >= HARD * 0.5 { 1.0 } else { (s / 10.0).max(0.0).sqrt() }
}

trait Lin: Copy + Default + Send + Sync + Add<Output = Self> + Sub<Output = Self> + Mul<f32, Output = Self> {}
impl Lin for f32 {}
impl Lin for Vec2 {}
impl Lin for Vec3 {}
impl Lin for Vec4 {}

const GRAIN: usize = 4096;
fn par<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
	(0..n).into_par_iter().with_min_len(GRAIN).map(f).collect()
}

/// Connectivity of one level. `quads`: face f owns corners 4f..4f+4 and `off` is empty.
struct Level {
	nv: usize,
	off: Vec<u32>,
	cv: Vec<u32>,
	ce: Vec<u32>,
	ev: Vec<[u32; 2]>,
	/// two corners that lie on the edge, and how many there are
	ec: Vec<[u32; 2]>,
	en: Vec<u8>,
}
impl Level {
	fn faces(&self) -> usize {
		if self.off.is_empty() { self.cv.len() / 4 } else { self.off.len() - 1 }
	}
	fn range(&self, f: usize) -> std::ops::Range<usize> {
		if self.off.is_empty() { 4 * f..4 * f + 4 } else { self.off[f] as usize..self.off[f + 1] as usize }
	}
	fn new(nv: usize, off: Vec<u32>, cv: Vec<u32>, ce: Vec<u32>, ev: Vec<[u32; 2]>) -> Level {
		let mut ec = vec![[NIL; 2]; ev.len()];
		let mut en = vec![0u8; ev.len()];
		for (c, &e) in ce.iter().enumerate() {
			let e = e as usize;
			if en[e] < 2 {
				ec[e][en[e] as usize] = c as u32;
			}
			en[e] = en[e].saturating_add(1);
		}
		Level { nv, off, cv, ce, ev, ec, en }
	}
	fn corner_faces(&self) -> Vec<u32> {
		if self.off.is_empty() {
			return par(self.cv.len(), |c| c as u32 / 4);
		}
		let mut v = vec![0; self.cv.len()];
		for f in 0..self.faces() {
			v[self.range(f)].fill(f as u32);
		}
		v
	}
	/// next and previous corner
	fn ring(&self, c: usize, f: usize) -> (usize, usize) {
		let r = self.range(f);
		(if c + 1 == r.end { r.start } else { c + 1 }, if c == r.start { r.end - 1 } else { c - 1 })
	}
	fn refine(&self, cf: &[u32]) -> Level {
		let (nv, ne, nf, nc) = (self.nv as u32, self.ev.len() as u32, self.faces() as u32, self.cv.len());
		let half = |e: u32, v: u32| 2 * e + (self.ev[e as usize][0] != v) as u32;
		let mut cv = vec![0u32; nc * 4];
		let mut ce = vec![0u32; nc * 4];
		cv.par_chunks_exact_mut(4 * GRAIN.min(1 << 14)).zip(ce.par_chunks_exact_mut(4 * GRAIN.min(1 << 14))).enumerate().for_each(|(k, (a, b))| self.quads(k * GRAIN, a, b, cf, nv, ne, half));
		let done = nc / GRAIN * GRAIN;
		self.quads(done, &mut cv[done * 4..], &mut ce[done * 4..], cf, nv, ne, half);
		let ev = par(2 * ne as usize + nc, |i| {
			if i < 2 * ne as usize {
				let [a, b] = self.ev[i / 2];
				let m = nv + i as u32 / 2;
				if i % 2 == 0 { [a, m] } else { [m, b] }
			} else {
				let c = i - 2 * ne as usize;
				[nv + self.ce[c], nv + ne + cf[c]]
			}
		});
		let ec = par(ev.len(), |i| {
			if i < 2 * ne as usize {
				let v = self.ev[i / 2][i % 2];
				self.ec[i / 2].map(|c| {
					if c == NIL {
						NIL
					} else if self.cv[c as usize] == v {
						4 * c
					} else {
						4 * self.ring(c as usize, cf[c as usize] as usize).0 as u32 + 3
					}
				})
			} else {
				let c = i - 2 * ne as usize;
				[4 * c as u32 + 1, 4 * self.ring(c, cf[c] as usize).0 as u32 + 2]
			}
		});
		let en = par(ev.len(), |i| if i < 2 * ne as usize { self.en[i / 2] } else { 2 });
		Level { nv: (nv + ne + nf) as usize, off: Vec::new(), cv, ce, ev, ec, en }
	}
	fn quads(&self, first: usize, cv: &mut [u32], ce: &mut [u32], cf: &[u32], nv: u32, ne: u32, half: impl Fn(u32, u32) -> u32) {
		for (i, (a, b)) in cv.as_chunks_mut::<4>().0.iter_mut().zip(ce.as_chunks_mut::<4>().0).enumerate() {
			let c = first + i;
			let f = cf[c] as usize;
			let (_, p) = self.ring(c, f);
			let (v, e, q) = (self.cv[c], self.ce[c], self.ce[p]);
			a.copy_from_slice(&[v, nv + e, nv + ne + f as u32, nv + q]);
			b.copy_from_slice(&[half(e, v), 2 * ne + c as u32, 2 * ne + p as u32, half(q, v)]);
		}
	}
	/// One smoothing step for a value per vertex. `se`: sharpness per edge, `sv`: per vertex.
	fn points<P: Lin>(&self, p: &[P], cf: &[u32], smooth: bool, se: &(dyn Fn(usize) -> f32 + Sync), sv: &(dyn Fn(usize) -> f32 + Sync)) -> Vec<P> {
		let (nv, ne, nf) = (self.nv, self.ev.len(), self.faces());
		let fp: Vec<P> = if self.off.is_empty() {
			par(nf, |f| (p[self.cv[4 * f] as usize] + p[self.cv[4 * f + 1] as usize] + p[self.cv[4 * f + 2] as usize] + p[self.cv[4 * f + 3] as usize]) * 0.25)
		} else {
			par(nf, |f| {
				let r = self.range(f);
				let n = r.len() as f32;
				r.fold(P::default(), |a, c| a + p[self.cv[c] as usize]) * (1.0 / n)
			})
		};
		let mid = |e: usize| (p[self.ev[e][0] as usize] + p[self.ev[e][1] as usize]) * 0.5;
		let ep: Vec<P> = par(ne, |e| {
			let s = se(e);
			let m = mid(e);
			if !smooth || s >= 1.0 || self.en[e] != 2 {
				return m;
			}
			let [a, b] = self.ec[e];
			let q = m * 0.5 + (fp[cf[a as usize] as usize] + fp[cf[b as usize] as usize]) * 0.25;
			q + (m - q) * s
		});
		let vp: Vec<P> = if smooth { self.moved(p, &fp, cf, se, sv) } else { p.to_vec() };
		let mut out = vp;
		out.reserve_exact(ne + nf);
		debug_assert_eq!(out.len(), nv);
		out.par_extend(ep.into_par_iter().with_min_len(GRAIN));
		out.par_extend(fp.into_par_iter().with_min_len(GRAIN));
		out
	}
	fn moved<P: Lin>(&self, p: &[P], fp: &[P], cf: &[u32], se: &(dyn Fn(usize) -> f32 + Sync), sv: &(dyn Fn(usize) -> f32 + Sync)) -> Vec<P> {
		// sums at every vertex: neighbours along edges, faces, and what the sharp edges say
		#[derive(Clone, Copy)]
		struct At<P> {
			e: P,
			f: P,
			sharp: P,
			ne: u32,
			nf: u32,
			ns: u32,
			s: f32,
		}
		let mut at = vec![At { e: P::default(), f: P::default(), sharp: P::default(), ne: 0, nf: 0, ns: 0, s: 0.0 }; self.nv];
		for (e, v) in self.ev.iter().enumerate() {
			let s = if self.en[e] == 2 { se(e) } else { HARD };
			for k in 0..2 {
				let (a, o) = (&mut at[v[k] as usize], p[v[1 - k] as usize]);
				a.e = a.e + o;
				a.ne += 1;
				if s > 0.0 {
					a.sharp = a.sharp + o;
					a.ns += 1;
					a.s += s;
				}
			}
		}
		for (c, &v) in self.cv.iter().enumerate() {
			let a = &mut at[v as usize];
			a.f = a.f + fp[cf[c] as usize];
			a.nf += 1;
		}
		par(self.nv, |v| {
			let (a, me) = (&at[v], p[v]);
			if a.ne == 0 {
				return me;
			}
			let n = a.ne as f32;
			let soft = |r: u32| match r {
				0 | 1 if a.nf == 0 => me,
				// (F + 2 R + (n - 3) P) / n with R the mean of the edge middles = (P + E) / 2
				0 | 1 => {
					let (f, e) = (a.f * (1.0 / a.nf as f32), a.e * (1.0 / n));
					(f + e + me * (n - 2.0)) * (1.0 / n)
				}
				2 => me * 0.75 + a.sharp * 0.125,
				_ => me,
			};
			let mut q = soft(a.ns);
			if a.ns >= 2 {
				let s = a.s / a.ns as f32;
				if s < 1.0 {
					let r = soft(0);
					q = r + (q - r) * s;
				}
			}
			let s = sv(v).min(1.0);
			if s > 0.0 { q + (me - q) * s } else { q }
		})
	}
	/// Limit position of every vertex of an all-quad level.
	fn limit<P: Lin>(&self, p: &[P], se: &(dyn Fn(usize) -> f32 + Sync), sv: &(dyn Fn(usize) -> f32 + Sync)) -> Vec<P> {
		let mut e = vec![(P::default(), 0u32); self.nv];
		let mut sharp = vec![(P::default(), 0u32); self.nv];
		let mut d = vec![(P::default(), 0u32); self.nv];
		for (i, v) in self.ev.iter().enumerate() {
			let hard = self.en[i] != 2 || se(i) > 0.0;
			for k in 0..2 {
				let (a, o) = (v[k] as usize, p[v[1 - k] as usize]);
				e[a] = (e[a].0 + o, e[a].1 + 1);
				if hard {
					sharp[a] = (sharp[a].0 + o, sharp[a].1 + 1);
				}
			}
		}
		for q in self.cv.as_chunks::<4>().0 {
			for k in 0..4 {
				let a = &mut d[q[k] as usize];
				*a = (a.0 + p[q[(k + 2) % 4] as usize], a.1 + 1);
			}
		}
		par(self.nv, |v| {
			if sv(v) > 0.0 || e[v].1 == 0 {
				return p[v];
			}
			match sharp[v].1 {
				0 | 1 if d[v].1 > 0 => {
					let n = e[v].1 as f32;
					(p[v] * (n * n) + e[v].0 * 4.0 + d[v].0) * (1.0 / (n * (n + 5.0)))
				}
				2 => (p[v] * 4.0 + sharp[v].0) * (1.0 / 6.0),
				_ => p[v],
			}
		})
	}
}

/// Values per corner that belong together form their own surface: vertices where neighbouring corners agree.
fn uv_level(m: &Mesh, uv: &[Vec2]) -> (Level, Vec<Vec2>, Vec<bool>) {
	let nc = m.corners();
	let mut start = vec![0u32; m.verts() + 1];
	m.corner_verts.iter().for_each(|&v| start[v as usize + 1] += 1);
	for v in 0..m.verts() {
		start[v + 1] += start[v];
	}
	let mut fill = start.clone();
	let mut at = vec![0u32; nc];
	for (c, &v) in m.corner_verts.iter().enumerate() {
		at[fill[v as usize] as usize] = c as u32;
		fill[v as usize] += 1;
	}
	let mut cv = vec![NIL; nc];
	let mut p = Vec::new();
	for v in 0..m.verts() {
		let l = &at[start[v] as usize..start[v + 1] as usize];
		for (i, &c) in l.iter().enumerate() {
			let u = uv[c as usize];
			cv[c as usize] = match l[..i].iter().find(|&&o| uv[o as usize].abs_diff_eq(u, 1e-6)) {
				Some(&o) => cv[o as usize],
				None => {
					p.push(u);
					p.len() as u32 - 1
				}
			};
		}
	}
	let mut first = vec![NIL; m.edges.len()];
	let mut ev: Vec<[u32; 2]> = Vec::with_capacity(m.edges.len());
	let mut link: Vec<u32> = Vec::with_capacity(m.edges.len());
	let mut ce = vec![0u32; nc];
	for f in 0..m.faces() {
		let r = m.face_range(f);
		for c in r.clone() {
			let n = if c + 1 == r.end { r.start } else { c + 1 };
			let k = [cv[c], cv[n]];
			let e = m.corner_edges[c] as usize;
			let mut x = first[e];
			while x != NIL && ev[x as usize] != k && ev[x as usize] != [k[1], k[0]] {
				x = link[x as usize];
			}
			if x == NIL {
				x = ev.len() as u32;
				ev.push(k);
				link.push(first[e]);
				first[e] = x;
			}
			ce[c] = x;
		}
	}
	let l = Level::new(p.len(), m.face_offsets.to_vec(), cv, ce, ev);
	// points where a border turns a corner: one face only, or more than two borders
	let mut faces = vec![0u32; p.len()];
	l.cv.iter().for_each(|&v| faces[v as usize] += 1);
	let mut borders = vec![0u32; p.len()];
	l.ev.iter().zip(&l.en).filter(|x| *x.1 != 2).for_each(|x| x.0.iter().for_each(|&v| borders[v as usize] += 1));
	let corner = faces.iter().zip(&borders).map(|(f, b)| *f == 1 || *b > 2).collect();
	(l, p, corner)
}

fn corner_attr<P: Lin>(a: &[P], l: &Level, cf: &[u32]) -> Vec<P> {
	let mean: Vec<P> = par(l.faces(), |f| {
		let r = l.range(f);
		let n = r.len() as f32;
		r.fold(P::default(), |s, c| s + a[c]) * (1.0 / n)
	});
	(0..a.len()).into_par_iter().with_min_len(GRAIN).flat_map_iter(|c| {
		let (n, p) = l.ring(c, cf[c] as usize);
		[a[c], (a[c] + a[n]) * 0.5, mean[cf[c] as usize], (a[c] + a[p]) * 0.5]
	}).collect()
}

/// `levels` rounds of subdivision. All attributes, shape keys and materials go along.
pub fn catmull_clark(m: &Mesh, levels: u32, o: &Options) -> Mesh {
	let mut out = m.clone();
	if levels == 0 || m.verts() == 0 {
		return out;
	}
	let mut attrs = std::mem::take(&mut out.attrs);
	attrs.retain(|n, _| !n.starts_with(".select") && !n.starts_with(".hide") && n != attr::NORMAL);
	let mut l = Level::new(m.verts(), m.face_offsets.to_vec(), m.corner_verts.to_vec(), m.corner_edges.to_vec(), m.edges.to_vec());
	let take = |a: &mut std::collections::BTreeMap<String, Attribute>, n: &str| match a.remove(n) {
		Some(Attribute { data: AttrData::F32(b), .. }) if o.creases && o.smooth && b.iter().any(|x| *x > 0.0) => Some(b.iter().map(|&c| sharpness(c)).collect::<Vec<f32>>()),
		Some(x) => {
			a.insert(n.into(), x);
			None
		}
		None => None,
	};
	let mut se = take(&mut attrs, attr::CREASE);
	let mut sv = take(&mut attrs, attr::CREASE_VERT);
	if o.keep_corners && o.smooth {
		let mut n = vec![[0u32; 2]; m.verts()];
		m.corner_verts.iter().for_each(|&v| n[v as usize][0] += 1);
		l.ev.iter().zip(&l.en).filter(|x| *x.1 == 1).for_each(|x| x.0.iter().for_each(|&v| n[v as usize][1] += 1));
		if n.contains(&[1, 2]) {
			let s = sv.get_or_insert_with(|| vec![0.0; m.verts()]);
			n.iter().zip(s).filter(|x| *x.0 == [1, 2]).for_each(|x| *x.1 = HARD);
		}
	}
	let mut uvs: Vec<(String, Level, Vec<Vec2>, Vec<f32>)> = Vec::new();
	if o.smooth && o.uv != UvSmooth::None {
		let names: Vec<String> = attrs.iter().filter(|(_, a)| a.domain == Domain::Corner && matches!(a.data, AttrData::Vec2(_))).map(|x| x.0.clone()).collect();
		for n in names {
			if let Some(Attribute { data: AttrData::Vec2(b), .. }) = attrs.remove(&n) {
				let (l, p, corner) = uv_level(m, &b);
				let mut fixed: Vec<f32> = match o.uv {
					UvSmooth::PreserveCorners => corner.iter().map(|&c| if c { HARD } else { 0.0 }).collect(),
					_ => vec![0.0; p.len()],
				};
				if o.uv == UvSmooth::PreserveBoundaries {
					l.ev.iter().zip(&l.en).filter(|x| *x.1 != 2).for_each(|x| x.0.iter().for_each(|&v| fixed[v as usize] = HARD));
				}
				uvs.push((n, l, p, fixed));
			}
		}
	}
	let mut pos = m.positions.to_vec();
	let mut keys: Vec<Vec<Vec3>> = m.shape_keys.iter().map(|k| k.positions.to_vec()).collect();
	for step in 0..levels {
		let cf = l.corner_faces();
		let next = l.refine(&cf);
		{
			let e = |i: usize| se.as_ref().map_or(0.0, |s| s[i]);
			let v = |i: usize| sv.as_ref().map_or(0.0, |s| s[i]);
			pos = l.points(&pos, &cf, o.smooth, &e, &v);
			for k in &mut keys {
				*k = l.points(k, &cf, o.smooth, &e, &v);
			}
		}
		for (_, ul, p, fixed) in &mut uvs {
			let n = ul.refine(&cf);
			*p = ul.points(p, &cf, true, &|_| 0.0, &|i| fixed[i]);
			// new points on a fixed border are fixed too
			let keep = o.uv == UvSmooth::PreserveBoundaries;
			fixed.reserve(n.nv - fixed.len());
			fixed.extend(ul.en.iter().map(|&c| if keep && c != 2 { HARD } else { 0.0 }));
			fixed.resize(n.nv, 0.0);
			*ul = n;
		}
		let (nv, ne, nf) = (l.nv, l.ev.len(), l.faces());
		for a in attrs.values_mut() {
			let edge = |i: usize| l.ev[i];
			macro_rules! verts {
				($b:ident, $k:ident) => {
					AttrData::$k(l.points(&$b, &cf, false, &|_| 0.0, &|_| 0.0).into())
				};
			}
			a.data = match (a.domain, &a.data) {
				(Domain::Face, d) => gather(d, &cf),
				(Domain::Edge, d) => gather(d, &par(2 * ne + cf.len(), |i| if i < 2 * ne { i as u32 / 2 } else { NIL })),
				(Domain::Vertex, AttrData::F32(b)) => verts!(b, F32),
				(Domain::Vertex, AttrData::Vec2(b)) => verts!(b, Vec2),
				(Domain::Vertex, AttrData::Vec3(b)) => verts!(b, Vec3),
				(Domain::Vertex, AttrData::Vec4(b)) => verts!(b, Vec4),
				(Domain::Vertex, d) => gather(d, &par(nv + ne + nf, |i| if i < nv { i as u32 } else if i < nv + ne { edge(i - nv)[0] } else { l.cv[l.range(i - nv - ne).start] })),
				(Domain::Corner, AttrData::F32(b)) => AttrData::F32(corner_attr(b, &l, &cf).into()),
				(Domain::Corner, AttrData::Vec2(b)) => AttrData::Vec2(corner_attr(b, &l, &cf).into()),
				(Domain::Corner, AttrData::Vec3(b)) => AttrData::Vec3(corner_attr(b, &l, &cf).into()),
				(Domain::Corner, AttrData::Vec4(b)) => AttrData::Vec4(corner_attr(b, &l, &cf).into()),
				(Domain::Corner, d) => gather(d, &par(4 * cf.len(), |i| i as u32 / 4)),
			};
		}
		se = se.map(|s| par(2 * ne + cf.len(), |i| if i >= 2 * ne { 0.0 } else if s[i / 2] >= HARD * 0.5 { HARD } else { (s[i / 2] - 1.0).max(0.0) }));
		sv = sv.map(|s| par(nv + ne + nf, |i| if i >= nv { 0.0 } else if s[i] >= HARD * 0.5 { HARD } else { (s[i] - 1.0).max(0.0) }));
		l = next;
		if step + 1 == levels && o.limit && o.smooth {
			let e = |i: usize| se.as_ref().map_or(0.0, |s| s[i]);
			let v = |i: usize| sv.as_ref().map_or(0.0, |s| s[i]);
			pos = l.limit(&pos, &e, &v);
			for k in &mut keys {
				*k = l.limit(k, &e, &v);
			}
		}
	}
	for (n, ul, p, _) in uvs {
		attrs.insert(n, Attribute { domain: Domain::Corner, data: AttrData::Vec2(par(ul.cv.len(), |c| p[ul.cv[c] as usize]).into()) });
	}
	if let Some(s) = se {
		attrs.insert(attr::CREASE.into(), Attribute { domain: Domain::Edge, data: AttrData::F32(s.iter().map(|&s| crease(s)).collect()) });
	}
	if let Some(s) = sv {
		attrs.insert(attr::CREASE_VERT.into(), Attribute { domain: Domain::Vertex, data: AttrData::F32(s.iter().map(|&s| crease(s)).collect()) });
	}
	for (k, p) in out.shape_keys.iter_mut().zip(keys) {
		k.positions = p.into();
	}
	out.positions = pos.into();
	out.face_offsets = par(l.faces() + 1, |f| 4 * f as u32).into();
	out.edges = l.ev.into();
	out.corner_verts = l.cv.into();
	out.corner_edges = l.ce.into();
	out.attrs = attrs;
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	#[test]
	fn a_cube_becomes_what_the_paper_says() {
		let m = catmull_clark(&prim::cube(2.0), 1, &Options::default());
		m.check().unwrap();
		assert_eq!((m.verts(), m.edges.len(), m.faces()), (26, 48, 24));
		assert!(closed(&m));
		let p = &m.positions;
		assert!(p[7].abs_diff_eq(Vec3::splat(5.0 / 9.0), 1e-6), "{}", p[7]);
		assert!(p[8..20].iter().all(|e| (e.abs().max_element() - 0.75).abs() < 1e-6 && e.abs().min_element() == 0.0));
		assert!(p[20..].iter().all(|f| (f.length() - 1.0).abs() < 1e-6));
	}
	#[test]
	fn limit_positions_do_not_move_any_more() {
		let base = noisy(prim::cube(2.0), 0.3, 3);
		let near = catmull_clark(&base, 7, &Options::default());
		let lim = catmull_clark(&base, 2, &Options { limit: true, ..Default::default() });
		// vertex i of a coarse level is vertex i of every finer one
		for i in 0..lim.verts() {
			assert!(lim.positions[i].distance(near.positions[i]) < 2e-3, "{i}: {} {}", lim.positions[i], near.positions[i]);
		}
	}
	#[test]
	fn a_full_crease_stays_and_open_edges_are_curves() {
		let mut c = prim::cube(2.0);
		let n = c.edges.len();
		c.set_attr(attr::CREASE, Domain::Edge, AttrData::F32(vec![1.0; n].into()));
		let m = catmull_clark(&c, 3, &Options::default());
		assert!((volume(&m) - 8.0).abs() < 1e-4, "{}", volume(&m));
		let g = catmull_clark(&prim::grid(2.0, 1, 1), 4, &Options::default());
		g.check().unwrap();
		// the corner of a square goes to (a + 6 v + b) / 8, again and again; the limit is (a + 4 v + b) / 6
		assert!((g.positions[0].x + 2.0 / 3.0).abs() < 0.01, "{}", g.positions[0]);
		let g = catmull_clark(&prim::grid(2.0, 1, 1), 4, &Options { keep_corners: true, ..Default::default() });
		assert_eq!(g.positions[0].x, -1.0);
	}
	#[test]
	fn everything_survives() {
		for m in zoo() {
			for o in [Options::default(), Options { smooth: false, ..Default::default() }, Options { uv: UvSmooth::All, limit: true, ..Default::default() }] {
				let s = catmull_clark(&m, 2, &o);
				s.check().unwrap_or_else(|e| panic!("{}: {e}", m.name));
				assert_eq!(euler(&s), euler(&m), "{}", m.name);
				assert_eq!(s.attrs.len(), m.attrs.len());
				if !o.smooth && m.name != "Skull" {
					assert!((area(&s) - area(&m)).abs() < 1e-3 * area(&m) + 1e-6, "{}", m.name);
				}
			}
		}
	}
	#[test]
	fn uv_borders_stay_put() {
		let m = catmull_clark(&prim::cube(2.0), 3, &Options::default());
		let uv = m.uvs().unwrap();
		// the unfolded cross covers six squares of a sixteenth
		let mut a = 0.0;
		m.triangulate(|_, t| {
			let [p, q, r] = t.map(|c| uv[c as usize]);
			a += (q - p).perp_dot(r - p) * 0.5;
		});
		assert!((a - 6.0 / 16.0).abs() < 1e-5, "{a}");
	}
}
