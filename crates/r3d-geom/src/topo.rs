//! The editing form of a mesh. Everything stays in flat arrays; edges of a vertex and corners of an edge are chained by
//! index, so elements can be added and removed anywhere in constant time and a million faces load in milliseconds.
//! Removed elements are only marked; `finish` packs the arrays again. Attributes, shape keys, selection and hiding travel
//! along with the elements they belong to.
use glam::Vec3;
use r3d_core::{AttrData, Attribute, Domain, Mesh, attr, newell};
use rayon::prelude::*;

pub const NIL: u32 = u32::MAX;

/// Where a new corner or vertex takes its attributes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Src {
	None,
	Copy(u32),
	/// from a to b
	Mix(u32, u32, f32),
}

#[derive(Clone, Debug)]
struct Col {
	name: String,
	data: AttrData,
}

const KEY: &str = "\u{1}key";

#[derive(Clone, Debug, Default)]
pub struct Topo {
	pub co: Vec<Vec3>,
	/// ends of every edge
	pub ev: Vec<[u32; 2]>,
	/// vertex, outgoing edge and face of every corner
	pub cv: Vec<u32>,
	pub ce: Vec<u32>,
	pub cf: Vec<u32>,
	/// first corner and number of corners of every face
	fr: Vec<[u32; 2]>,
	v_head: Vec<u32>,
	e_next: Vec<[u32; 2]>,
	e_head: Vec<u32>,
	c_next: Vec<u32>,
	pub vsel: Vec<u8>,
	pub esel: Vec<u8>,
	pub fsel: Vec<u8>,
	pub vhide: Vec<u8>,
	pub ehide: Vec<u8>,
	pub fhide: Vec<u8>,
	vdead: Vec<u8>,
	edead: Vec<u8>,
	fdead: Vec<u8>,
	dead: [usize; 3],
	moved_faces: bool,
	cols: [Vec<Col>; 4],
	rest: Mesh,
}

fn di(d: Domain) -> usize {
	match d {
		Domain::Vertex => 0,
		Domain::Edge => 1,
		Domain::Face => 2,
		Domain::Corner => 3,
	}
}

macro_rules! cols {
	($d:expr, $b:ident => $e:expr) => {
		match $d {
			AttrData::Bool(x) => { let $b = x.make_mut(); $e }
			AttrData::I32(x) => { let $b = x.make_mut(); $e }
			AttrData::F32(x) => { let $b = x.make_mut(); $e }
			AttrData::Vec2(x) => { let $b = x.make_mut(); $e }
			AttrData::Vec3(x) => { let $b = x.make_mut(); $e }
			AttrData::Vec4(x) => { let $b = x.make_mut(); $e }
		}
	};
}

/// `data[dst]` becomes the weighted mean of other elements; flags and numbers follow the heaviest.
pub fn mix_into(data: &mut AttrData, dst: usize, src: &[(u32, f32)]) {
	let heavy = || src.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|s| s.0 as usize);
	macro_rules! sum {
		($b:ident, $z:expr) => {{
			let b = $b.make_mut();
			let mut s = $z;
			for &(i, w) in src {
				s += b[i as usize] * w;
			}
			b[dst] = s;
		}};
	}
	match data {
		AttrData::Bool(b) => {
			if let Some(h) = heavy() {
				let b = b.make_mut();
				b[dst] = b[h];
			}
		}
		AttrData::I32(b) => {
			if let Some(h) = heavy() {
				let b = b.make_mut();
				b[dst] = b[h];
			}
		}
		AttrData::F32(b) => sum!(b, 0.0),
		AttrData::Vec2(b) => sum!(b, glam::Vec2::ZERO),
		AttrData::Vec3(b) => sum!(b, Vec3::ZERO),
		AttrData::Vec4(b) => sum!(b, glam::Vec4::ZERO),
	}
}

/// Like `mix_into`, from another array: every item names the place to write and what to mix.
pub fn mix_from(data: &mut AttrData, src: &AttrData, items: &[(u32, Vec<(u32, f32)>)]) {
	macro_rules! sum {
		($b:ident, $o:ident, $z:expr) => {{
			let b = $b.make_mut();
			for (i, l) in items {
				let mut s = $z;
				l.iter().for_each(|&(j, w)| s += $o[j as usize] * w);
				b[*i as usize] = s;
			}
		}};
		($b:ident, $o:ident) => {{
			let b = $b.make_mut();
			for (i, l) in items {
				if let Some(h) = l.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
					b[*i as usize] = $o[h.0 as usize];
				}
			}
		}};
	}
	match (data, src) {
		(AttrData::Bool(b), AttrData::Bool(o)) => sum!(b, o),
		(AttrData::I32(b), AttrData::I32(o)) => sum!(b, o),
		(AttrData::F32(b), AttrData::F32(o)) => sum!(b, o, 0.0),
		(AttrData::Vec2(b), AttrData::Vec2(o)) => sum!(b, o, glam::Vec2::ZERO),
		(AttrData::Vec3(b), AttrData::Vec3(o)) => sum!(b, o, Vec3::ZERO),
		(AttrData::Vec4(b), AttrData::Vec4(o)) => sum!(b, o, glam::Vec4::ZERO),
		_ => {}
	}
}

/// `AttrData::gather` on all cores.
pub fn gather(d: &AttrData, map: &[u32]) -> AttrData {
	if map.len() < 1 << 15 {
		return d.gather(map);
	}
	macro_rules! g {
		($b:ident, $k:ident) => {
			AttrData::$k(map.par_iter().with_min_len(8192).map(|&i| $b.get(i as usize).copied().unwrap_or_default()).collect::<Vec<_>>().into())
		};
	}
	match d {
		AttrData::Bool(b) => g!(b, Bool),
		AttrData::I32(b) => g!(b, I32),
		AttrData::F32(b) => g!(b, F32),
		AttrData::Vec2(b) => g!(b, Vec2),
		AttrData::Vec3(b) => g!(b, Vec3),
		AttrData::Vec4(b) => g!(b, Vec4),
	}
}

/// Mean value coordinates of a point in a polygon (Hormann & Floater 2006). Good for concave polygons and on their edges.
pub fn polygon_weights(p: Vec3, poly: &[Vec3]) -> Vec<f32> {
	let n = poly.len();
	let nor = newell(poly.iter().copied()).normalize_or(Vec3::Z);
	let s: Vec<Vec3> = poly.iter().map(|&q| { let d = q - p; d - nor * nor.dot(d) }).collect();
	let r: Vec<f32> = s.iter().map(|d| d.length()).collect();
	let size = r.iter().copied().fold(0.0, f32::max).max(1e-20);
	let mut w = vec![0.0; n];
	if let Some(i) = r.iter().position(|&x| x <= size * 1e-6) {
		w[i] = 1.0;
		return w;
	}
	let area: Vec<f32> = (0..n).map(|i| s[i].cross(s[(i + 1) % n]).dot(nor)).collect();
	let dot: Vec<f32> = (0..n).map(|i| s[i].dot(s[(i + 1) % n])).collect();
	for i in 0..n {
		let j = (i + 1) % n;
		if area[i].abs() <= size * size * 1e-6 && dot[i] <= 0.0 {
			w[i] = r[j] / (r[i] + r[j]);
			w[j] = r[i] / (r[i] + r[j]);
			return w;
		}
	}
	for i in 0..n {
		let h = (i + n - 1) % n;
		// tan of half the angle between neighbours
		let tan = |k: usize, a: f32, b: f32| if area[k].abs() > 1e-30 { (a * b - dot[k]) / area[k] } else { 0.0 };
		w[i] = (tan(h, r[h], r[i]) + tan(i, r[i], r[(i + 1) % n])) / r[i];
	}
	let sum: f32 = w.iter().sum();
	if sum.abs() < 1e-20 || !sum.is_finite() {
		return vec![1.0 / n as f32; n];
	}
	w.iter_mut().for_each(|x| *x /= sum);
	w
}

fn flags(m: &mut Mesh, name: &str, n: usize) -> Vec<u8> {
	match m.attrs.remove(name) {
		Some(Attribute { data: AttrData::Bool(b), .. }) if b.len() == n => b.into_vec(),
		_ => vec![0; n],
	}
}

/// A range the other way round, with the first still in front.
pub fn behind<T: Copy>(r: std::ops::Range<T>) -> impl Iterator<Item = T>
where
	std::ops::Range<T>: DoubleEndedIterator<Item = T>,
{
	let mut l = r;
	l.next().into_iter().chain(l.rev())
}
impl Topo {
	pub fn new(m: &Mesh) -> Topo {
		let mut rest = m.clone();
		let (nv, ne, nf, nc) = (m.verts(), m.edges.len(), m.faces(), m.corners());
		let vsel = flags(&mut rest, attr::SEL_VERT, nv);
		let esel = flags(&mut rest, attr::SEL_EDGE, ne);
		let fsel = flags(&mut rest, attr::SEL_FACE, nf);
		let vhide = flags(&mut rest, attr::HIDE_VERT, nv);
		let ehide = flags(&mut rest, attr::HIDE_EDGE, ne);
		let fhide = flags(&mut rest, attr::HIDE_FACE, nf);
		let mut t = Topo {
			co: m.positions.to_vec(),
			ev: m.edges.to_vec(),
			cv: m.corner_verts.to_vec(),
			ce: m.corner_edges.to_vec(),
			cf: vec![0; nc],
			fr: (0..nf).map(|f| [m.face_offsets[f], m.face_offsets[f + 1] - m.face_offsets[f]]).collect(),
			v_head: vec![NIL; nv],
			e_next: vec![[NIL; 2]; ne],
			e_head: vec![NIL; ne],
			c_next: vec![NIL; nc],
			vsel,
			esel,
			fsel,
			vhide,
			ehide,
			fhide,
			vdead: vec![0; nv],
			edead: vec![0; ne],
			fdead: vec![0; nf],
			..Default::default()
		};
		for (n, a) in std::mem::take(&mut rest.attrs) {
			t.cols[di(a.domain)].push(Col { name: n, data: a.data });
		}
		for (i, k) in rest.shape_keys.iter_mut().enumerate() {
			t.cols[0].push(Col { name: format!("{KEY}{i}"), data: AttrData::Vec3(std::mem::take(&mut k.positions)) });
		}
		(rest.positions, rest.edges, rest.corner_verts, rest.corner_edges, rest.face_offsets) = Default::default();
		t.rest = rest;
		// back to front, so that chains run in ascending order
		for e in (0..ne).rev() {
			let [a, b] = t.ev[e];
			t.e_next[e] = [t.v_head[a as usize], if a == b { NIL } else { t.v_head[b as usize] }];
			(t.v_head[a as usize], t.v_head[b as usize]) = (e as u32, e as u32);
		}
		for f in (0..nf).rev() {
			let [s, n] = t.fr[f];
			for c in (s..s + n).rev() {
				let e = t.ce[c as usize] as usize;
				t.cf[c as usize] = f as u32;
				t.c_next[c as usize] = t.e_head[e];
				t.e_head[e] = c;
			}
		}
		t
	}

	/// Back to the packed form. Elements keep their order; new ones come last.
	pub fn finish(mut self) -> Mesh {
		let mut m = std::mem::take(&mut self.rest);
		let mut cols = std::mem::take(&mut self.cols);
		let keep = |dead: &[u8]| -> Vec<u32> { (0..dead.len() as u32).filter(|&i| dead[i as usize] == 0).collect() };
		let renumber = |k: &[u32], n: usize| {
			let mut r = vec![NIL; n];
			k.iter().enumerate().for_each(|(i, &o)| r[o as usize] = i as u32);
			r
		};
		let pick = |v: &[u8], k: &Option<Vec<u32>>| -> Vec<u8> { k.as_ref().map_or_else(|| v.to_vec(), |k| k.iter().map(|&i| v[i as usize]).collect()) };
		let kv = (self.dead[0] > 0).then(|| keep(&self.vdead));
		let ke = (self.dead[1] > 0).then(|| keep(&self.edead));
		let kf = (self.dead[2] > 0).then(|| keep(&self.fdead));
		let nf = self.fr.len() - self.dead[2];
		let mut off = Vec::with_capacity(nf + 1);
		off.push(0u32);
		let mut at = 0;
		let faces = |i: usize| kf.as_ref().map_or(i, |k| k[i] as usize);
		for i in 0..nf {
			at += self.fr[faces(i)][1];
			off.push(at);
		}
		let kc = (kf.is_some() || self.moved_faces).then(|| {
			let mut k = Vec::with_capacity(at as usize);
			for i in 0..nf {
				let [s, n] = self.fr[faces(i)];
				k.extend(s..s + n);
			}
			k
		});
		if let Some(k) = &kc {
			self.cv = k.iter().map(|&c| self.cv[c as usize]).collect();
			self.ce = k.iter().map(|&c| self.ce[c as usize]).collect();
		}
		if let Some(k) = &ke {
			let r = renumber(k, self.ev.len());
			self.ce.par_iter_mut().with_min_len(8192).for_each(|e| *e = r[*e as usize]);
			self.ev = k.iter().map(|&e| self.ev[e as usize]).collect();
		}
		if let Some(k) = &kv {
			let r = renumber(k, self.co.len());
			self.cv.par_iter_mut().with_min_len(8192).for_each(|v| *v = r[*v as usize]);
			self.ev.par_iter_mut().with_min_len(8192).for_each(|e| *e = e.map(|v| r[v as usize]));
			self.co = k.iter().map(|&v| self.co[v as usize]).collect();
		}
		for (name, dom, v, k) in [
			(attr::SEL_VERT, Domain::Vertex, &self.vsel, &kv),
			(attr::SEL_EDGE, Domain::Edge, &self.esel, &ke),
			(attr::SEL_FACE, Domain::Face, &self.fsel, &kf),
			(attr::HIDE_VERT, Domain::Vertex, &self.vhide, &kv),
			(attr::HIDE_EDGE, Domain::Edge, &self.ehide, &ke),
			(attr::HIDE_FACE, Domain::Face, &self.fhide, &kf),
		] {
			let v = pick(v, k);
			if v.par_iter().any(|x| *x != 0) {
				m.set_attr(name, dom, AttrData::Bool(v.into()));
			}
		}
		for (d, k) in [(Domain::Vertex, &kv), (Domain::Edge, &ke), (Domain::Face, &kf), (Domain::Corner, &kc)] {
			for c in std::mem::take(&mut cols[di(d)]) {
				let data = k.as_ref().map_or(c.data.clone(), |k| gather(&c.data, k));
				match c.name.strip_prefix(KEY) {
					Some(i) => {
						if let AttrData::Vec3(b) = data {
							m.shape_keys[i.parse::<usize>().unwrap()].positions = b;
						}
					}
					None => {
						m.attrs.insert(c.name, Attribute { domain: d, data });
					}
				}
			}
		}
		m.positions = self.co.into();
		m.edges = self.ev.into();
		m.face_offsets = off.into();
		m.corner_verts = self.cv.into();
		m.corner_edges = self.ce.into();
		crate::normals::complete(&mut m);
		m
	}

	// ---- looking around
	pub fn verts(&self) -> impl Iterator<Item = u32> + use<> {
		let d = self.vdead.clone();
		(0..d.len() as u32).filter(move |&i| d[i as usize] == 0)
	}
	pub fn edges(&self) -> impl Iterator<Item = u32> + use<> {
		let d = self.edead.clone();
		(0..d.len() as u32).filter(move |&i| d[i as usize] == 0)
	}
	pub fn faces(&self) -> impl Iterator<Item = u32> + use<> {
		let d = self.fdead.clone();
		(0..d.len() as u32).filter(move |&i| d[i as usize] == 0)
	}
	pub fn v_ok(&self, v: u32) -> bool {
		self.vdead.get(v as usize) == Some(&0)
	}
	pub fn e_ok(&self, e: u32) -> bool {
		self.edead.get(e as usize) == Some(&0)
	}
	pub fn f_ok(&self, f: u32) -> bool {
		self.fdead.get(f as usize) == Some(&0)
	}
	pub fn sel_verts(&self) -> Vec<u32> {
		(0..self.co.len() as u32).filter(|&v| self.vsel[v as usize] != 0 && self.v_ok(v) && self.vhide[v as usize] == 0).collect()
	}
	pub fn sel_edges(&self) -> Vec<u32> {
		(0..self.ev.len() as u32).filter(|&v| self.esel[v as usize] != 0 && self.e_ok(v) && self.ehide[v as usize] == 0).collect()
	}
	pub fn sel_faces(&self) -> Vec<u32> {
		(0..self.fr.len() as u32).filter(|&v| self.fsel[v as usize] != 0 && self.f_ok(v) && self.fhide[v as usize] == 0).collect()
	}
	pub fn len(&self, d: Domain) -> usize {
		match d {
			Domain::Vertex => self.co.len(),
			Domain::Edge => self.ev.len(),
			Domain::Face => self.fr.len(),
			Domain::Corner => self.cv.len(),
		}
	}
	pub fn size(&self, f: u32) -> usize {
		self.fr[f as usize][1] as usize
	}
	pub fn corners(&self, f: u32) -> std::ops::Range<u32> {
		let [s, n] = self.fr[f as usize];
		s..s + n
	}
	pub fn face_verts(&self, f: u32) -> &[u32] {
		let [s, n] = self.fr[f as usize];
		&self.cv[s as usize..(s + n) as usize]
	}
	pub fn face_edges(&self, f: u32) -> &[u32] {
		let [s, n] = self.fr[f as usize];
		&self.ce[s as usize..(s + n) as usize]
	}
	/// Corner after / before this one in its face.
	pub fn next(&self, c: u32) -> u32 {
		let [s, n] = self.fr[self.cf[c as usize] as usize];
		if c + 1 == s + n { s } else { c + 1 }
	}
	pub fn prev(&self, c: u32) -> u32 {
		let [s, n] = self.fr[self.cf[c as usize] as usize];
		if c == s { s + n - 1 } else { c - 1 }
	}
	pub fn other(&self, e: u32, v: u32) -> u32 {
		let [a, b] = self.ev[e as usize];
		if a == v { b } else { a }
	}
	pub fn edges_of(&self, v: u32) -> impl Iterator<Item = u32> + '_ {
		let mut e = self.v_head[v as usize];
		std::iter::from_fn(move || {
			(e != NIL).then(|| {
				let r = e;
				e = self.e_next[e as usize][(self.ev[e as usize][0] != v) as usize];
				r
			})
		})
	}
	/// Corners that lie along an edge, one per face side.
	pub fn corners_of(&self, e: u32) -> impl Iterator<Item = u32> + '_ {
		let mut c = self.e_head[e as usize];
		std::iter::from_fn(move || {
			(c != NIL).then(|| {
				let r = c;
				c = self.c_next[c as usize];
				r
			})
		})
	}
	pub fn faces_of(&self, e: u32) -> impl Iterator<Item = u32> + '_ {
		self.corners_of(e).map(|c| self.cf[c as usize])
	}
	/// Corners that sit on a vertex.
	pub fn corners_at(&self, v: u32) -> impl Iterator<Item = u32> + '_ {
		self.edges_of(v).flat_map(move |e| self.corners_of(e)).filter(move |&c| self.cv[c as usize] == v)
	}
	/// Number of faces on an edge.
	pub fn sides(&self, e: u32) -> usize {
		self.corners_of(e).count()
	}
	pub fn valence(&self, v: u32) -> usize {
		self.edges_of(v).count()
	}
	pub fn is_boundary(&self, e: u32) -> bool {
		let c = self.e_head[e as usize];
		c != NIL && self.c_next[c as usize] == NIL
	}
	/// The two corners of an ordinary edge between two faces.
	pub fn pair(&self, e: u32) -> Option<(u32, u32)> {
		let a = self.e_head[e as usize];
		if a == NIL {
			return None;
		}
		let b = self.c_next[a as usize];
		(b != NIL && self.c_next[b as usize] == NIL).then_some((a, b))
	}
	pub fn find_edge(&self, a: u32, b: u32) -> Option<u32> {
		self.edges_of(a).find(|&e| self.other(e, a) == b)
	}
	/// A face with exactly these vertices, in any order.
	pub fn find_face(&self, v: &[u32]) -> Option<u32> {
		self.corners_at(*v.first()?).map(|c| self.cf[c as usize]).find(|&f| self.size(f) == v.len() && self.face_verts(f).iter().all(|x| v.contains(x)))
	}
	pub fn face_normal(&self, f: u32) -> Vec3 {
		newell(self.face_verts(f).iter().map(|&v| self.co[v as usize])).normalize_or_zero()
	}
	pub fn face_area(&self, f: u32) -> f32 {
		newell(self.face_verts(f).iter().map(|&v| self.co[v as usize])).length() * 0.5
	}
	pub fn face_center(&self, f: u32) -> Vec3 {
		let v = self.face_verts(f);
		v.iter().map(|&v| self.co[v as usize]).sum::<Vec3>() / v.len() as f32
	}
	/// Vector from the corner's vertex to the next one.
	pub fn dir(&self, c: u32) -> Vec3 {
		self.co[self.cv[self.next(c) as usize] as usize] - self.co[self.cv[c as usize] as usize]
	}
	/// Angle of a face at a corner.
	pub fn angle(&self, c: u32) -> f32 {
		let a = self.dir(c);
		let b = -self.dir(self.prev(c));
		let w = a.angle_between(b);
		if w.is_finite() { w } else { 0.0 }
	}
	pub fn vert_normal(&self, v: u32) -> Vec3 {
		self.corners_at(v).map(|c| self.face_normal(self.cf[c as usize]) * self.angle(c)).sum::<Vec3>().normalize_or_zero()
	}
	/// Middle of the ends of an edge.
	pub fn mid(&self, e: u32) -> Vec3 {
		let [a, b] = self.ev[e as usize];
		(self.co[a as usize] + self.co[b as usize]) * 0.5
	}
	/// Angle between the faces of an edge, 0 = flat, negative = a valley.
	pub fn bend(&self, e: u32) -> Option<f32> {
		let (a, b) = self.pair(e)?;
		let (n, k) = (self.face_normal(self.cf[a as usize]), self.face_normal(self.cf[b as usize]));
		let s = n.cross(k).dot(self.dir(a));
		let w = n.angle_between(k);
		Some(if !w.is_finite() { 0.0 } else if s < 0.0 { -w } else { w })
	}

	// ---- attributes
	fn push(&mut self, d: Domain) {
		for c in &mut self.cols[di(d)] {
			cols!(&mut c.data, b => b.push(Default::default()));
		}
	}
	pub fn copy(&mut self, d: Domain, dst: u32, src: u32) {
		if src == NIL || dst == src {
			return;
		}
		let (i, j) = (dst as usize, src as usize);
		for c in &mut self.cols[di(d)] {
			cols!(&mut c.data, b => b[i] = b[j]);
		}
	}
	pub fn mix(&mut self, d: Domain, dst: u32, src: &[(u32, f32)]) {
		if src.is_empty() {
			return;
		}
		for c in &mut self.cols[di(d)] {
			mix_into(&mut c.data, dst as usize, src);
		}
	}
	pub fn from_src(&mut self, d: Domain, dst: u32, s: Src) {
		match s {
			Src::None => {}
			Src::Copy(i) => self.copy(d, dst, i),
			Src::Mix(a, b, t) => self.mix(d, dst, &[(a, 1.0 - t), (b, t)]),
		}
	}
	/// Array of a named attribute, made when missing.
	pub fn attr(&mut self, name: &str, d: Domain, like: AttrData) -> &mut AttrData {
		let n = self.len(d);
		let l = &mut self.cols[di(d)];
		let kind = std::mem::discriminant(&like);
		let i = match l.iter().position(|c| c.name == name) {
			Some(i) if std::mem::discriminant(&l[i].data) == kind => i,
			x => {
				if let Some(i) = x {
					l.remove(i);
				}
				l.push(Col { name: name.into(), data: like.zeros_like(n) });
				l.len() - 1
			}
		};
		&mut self.cols[di(d)][i].data
	}
	pub fn attr_ref(&self, name: &str, d: Domain) -> Option<&AttrData> {
		self.cols[di(d)].iter().find(|c| c.name == name).map(|c| &c.data)
	}
	pub fn remove_attr(&mut self, name: &str, d: Domain) {
		self.cols[di(d)].retain(|c| c.name != name);
	}
	pub fn bool(&self, name: &str, d: Domain, i: u32) -> bool {
		matches!(self.attr_ref(name, d), Some(AttrData::Bool(b)) if b[i as usize] != 0)
	}
	pub fn float(&self, name: &str, d: Domain, i: u32) -> f32 {
		match self.attr_ref(name, d) {
			Some(AttrData::F32(b)) => b[i as usize],
			_ => 0.0,
		}
	}
	pub fn int(&self, name: &str, d: Domain, i: u32) -> i32 {
		match self.attr_ref(name, d) {
			Some(AttrData::I32(b)) => b[i as usize],
			_ => 0,
		}
	}
	pub fn set_bool(&mut self, name: &str, d: Domain, i: u32, v: bool) {
		if !v && self.attr_ref(name, d).is_none() {
			return;
		}
		if let AttrData::Bool(b) = self.attr(name, d, AttrData::Bool(Default::default())) {
			b.make_mut()[i as usize] = v as u8;
		}
	}
	pub fn set_float(&mut self, name: &str, d: Domain, i: u32, v: f32) {
		if v == 0.0 && self.attr_ref(name, d).is_none() {
			return;
		}
		if let AttrData::F32(b) = self.attr(name, d, AttrData::F32(Default::default())) {
			b.make_mut()[i as usize] = v;
		}
	}
	pub fn set_int(&mut self, name: &str, d: Domain, i: u32, v: i32) {
		if v == 0 && self.attr_ref(name, d).is_none() {
			return;
		}
		if let AttrData::I32(b) = self.attr(name, d, AttrData::I32(Default::default())) {
			b.make_mut()[i as usize] = v;
		}
	}
	/// Names of the corner Vec2 attributes.
	pub fn uv_names(&self) -> Vec<String> {
		self.cols[3].iter().filter(|c| matches!(c.data, AttrData::Vec2(_))).map(|c| c.name.clone()).collect()
	}
	pub fn uv(&self, name: &str, c: u32) -> glam::Vec2 {
		match self.attr_ref(name, Domain::Corner) {
			Some(AttrData::Vec2(b)) => b[c as usize],
			_ => Default::default(),
		}
	}
	/// Kept normals of these faces no longer hold; `finish` computes new ones.
	pub fn drop_normals(&mut self, faces: impl IntoIterator<Item = u32>) {
		let Some(i) = self.cols[3].iter().position(|c| c.name == attr::NORMAL) else { return };
		for f in faces {
			let r = self.corners(f);
			if let AttrData::Vec3(b) = &mut self.cols[3][i].data {
				b.make_mut()[r.start as usize..r.end as usize].fill(Vec3::ZERO);
			}
		}
	}
	/// Move a vertex; shape keys go along by the same amount.
	pub fn set_co(&mut self, v: u32, p: Vec3) {
		let d = p - self.co[v as usize];
		self.co[v as usize] = p;
		for c in self.cols[0].iter_mut().filter(|c| c.name.starts_with(KEY)) {
			if let AttrData::Vec3(b) = &mut c.data {
				b.make_mut()[v as usize] += d;
			}
		}
	}
	/// Change the place of a vertex in all shape keys.
	pub fn map_keys(&mut self, v: u32, f: impl Fn(Vec3) -> Vec3) {
		for c in self.cols[0].iter_mut().filter(|c| c.name.starts_with(KEY)) {
			if let AttrData::Vec3(b) = &mut c.data {
				let p = &mut b.make_mut()[v as usize];
				*p = f(*p);
			}
		}
	}
	/// Names of the vertex groups on the mesh, with the prefix.
	pub fn group_attrs(&self) -> Vec<String> {
		self.cols[0].iter().filter(|c| c.name.starts_with(attr::GROUP)).map(|c| c.name.clone()).collect()
	}
	pub fn mesh_header(&self) -> &Mesh {
		&self.rest
	}
	pub fn header_mut(&mut self) -> &mut Mesh {
		&mut self.rest
	}

	// ---- building
	pub fn add_vert(&mut self, p: Vec3) -> u32 {
		self.co.push(p);
		self.v_head.push(NIL);
		self.vdead.push(0);
		self.vsel.push(0);
		self.vhide.push(0);
		self.push(Domain::Vertex);
		let v = self.co.len() as u32 - 1;
		for c in self.cols[0].iter_mut().filter(|c| c.name.starts_with(KEY)) {
			if let AttrData::Vec3(b) = &mut c.data {
				b.make_mut()[v as usize] = p;
			}
		}
		v
	}
	/// New vertex at `p` with the attributes of others. Shape keys keep their distance from the basis.
	pub fn add_vert_from(&mut self, p: Vec3, s: &[(u32, f32)]) -> u32 {
		let v = self.add_vert(p);
		self.mix(Domain::Vertex, v, s);
		if !self.rest.shape_keys.is_empty() {
			let base: Vec3 = s.iter().map(|&(i, w)| self.co[i as usize] * w).sum();
			for c in self.cols[0].iter_mut().filter(|c| c.name.starts_with(KEY)) {
				if let AttrData::Vec3(b) = &mut c.data {
					b.make_mut()[v as usize] += p - base;
				}
			}
		}
		v
	}
	pub fn dup_vert(&mut self, v: u32) -> u32 {
		self.add_vert_from(self.co[v as usize], &[(v, 1.0)])
	}
	pub fn lerp_vert(&mut self, a: u32, b: u32, t: f32) -> u32 {
		self.add_vert_from(self.co[a as usize].lerp(self.co[b as usize], t), &[(a, 1.0 - t), (b, t)])
	}
	/// The edge between two vertices, made when missing.
	pub fn add_edge(&mut self, a: u32, b: u32) -> u32 {
		debug_assert!(a != b);
		self.find_edge(a, b).unwrap_or_else(|| self.new_edge(a, b))
	}
	fn new_edge(&mut self, a: u32, b: u32) -> u32 {
		let e = self.ev.len() as u32;
		self.ev.push([a, b]);
		self.e_next.push([self.v_head[a as usize], self.v_head[b as usize]]);
		(self.v_head[a as usize], self.v_head[b as usize]) = (e, e);
		self.e_head.push(NIL);
		self.edead.push(0);
		self.esel.push(0);
		self.ehide.push(0);
		self.push(Domain::Edge);
		e
	}
	/// Like `add_edge`; a new edge takes the attributes of `like`.
	pub fn add_edge_like(&mut self, a: u32, b: u32, like: u32) -> u32 {
		match self.find_edge(a, b) {
			Some(e) => e,
			None => {
				let e = self.new_edge(a, b);
				self.copy(Domain::Edge, e, like);
				e
			}
		}
	}
	fn link(&mut self, c: u32, e: u32) {
		self.ce[c as usize] = e;
		self.c_next[c as usize] = self.e_head[e as usize];
		self.e_head[e as usize] = c;
	}
	fn unlink(&mut self, c: u32) {
		let e = self.ce[c as usize] as usize;
		let n = self.c_next[c as usize];
		if self.e_head[e] == c {
			self.e_head[e] = n;
			return;
		}
		let mut k = self.e_head[e];
		while self.c_next[k as usize] != c {
			k = self.c_next[k as usize];
		}
		self.c_next[k as usize] = n;
	}
	fn corners_for(&mut self, f: u32, verts: &[u32], src: impl Fn(usize) -> Src) -> u32 {
		let s = self.cv.len() as u32;
		let n = verts.len();
		for (i, &v) in verts.iter().enumerate() {
			self.cv.push(v);
			self.ce.push(NIL);
			self.cf.push(f);
			self.c_next.push(NIL);
			self.push(Domain::Corner);
			self.from_src(Domain::Corner, s + i as u32, src(i));
		}
		for i in 0..n {
			let e = self.add_edge(verts[i], verts[(i + 1) % n]);
			self.link(s + i as u32, e);
		}
		s
	}
	/// Make a face. None when it would be no polygon: fewer than three vertices, or one of them twice.
	pub fn add_face(&mut self, verts: &[u32], like: u32, src: impl Fn(usize) -> Src) -> Option<u32> {
		if verts.len() < 3 || (0..verts.len()).any(|i| verts[..i].contains(&verts[i])) {
			return None;
		}
		let f = self.fr.len() as u32;
		self.fr.push([0, 0]);
		self.fdead.push(0);
		self.fsel.push(0);
		self.fhide.push(0);
		self.push(Domain::Face);
		self.copy(Domain::Face, f, like);
		let s = self.corners_for(f, verts, src);
		self.fr[f as usize] = [s, verts.len() as u32];
		Some(f)
	}
	pub fn add_plain_face(&mut self, verts: &[u32]) -> Option<u32> {
		self.add_face(verts, NIL, |_| Src::None)
	}
	/// Give a face other corners; its own attributes stay. False (and unchanged) when that is no polygon.
	pub fn set_face(&mut self, f: u32, verts: &[u32], src: impl Fn(usize) -> Src) -> bool {
		if verts.len() < 3 || (0..verts.len()).any(|i| verts[..i].contains(&verts[i])) {
			return false;
		}
		for c in self.corners(f) {
			self.unlink(c);
		}
		let s = self.corners_for(f, verts, src);
		self.fr[f as usize] = [s, verts.len() as u32];
		self.moved_faces = true;
		true
	}
	/// Put a face on other vertices. Edges made on the way look like the ones they replace.
	pub fn remap_face(&mut self, f: u32, map: impl Fn(u32) -> u32) -> bool {
		let cs: Vec<u32> = self.corners(f).collect();
		let vs: Vec<u32> = cs.iter().map(|&c| map(self.cv[c as usize])).collect();
		for i in 0..cs.len() {
			let (a, b) = (vs[i], vs[(i + 1) % vs.len()]);
			if a != b {
				self.add_edge_like(a, b, self.ce[cs[i] as usize]);
			}
		}
		self.set_face(f, &vs, |i| Src::Copy(cs[i]))
	}
	/// Corners of a face with their share in a point on it.
	pub fn face_weights(&self, f: u32, p: Vec3) -> Vec<(u32, f32)> {
		let poly: Vec<Vec3> = self.face_verts(f).iter().map(|&v| self.co[v as usize]).collect();
		self.corners(f).zip(polygon_weights(p, &poly)).collect()
	}
	/// Corners of a face as they follow each other seen from behind. The first one stays the first: a quad is cut into
	/// triangles from there, and the surface must not change when it only turns round.
	pub fn behind(&self, f: u32) -> Vec<u32> {
		behind(self.corners(f)).collect()
	}
	/// The same corners in the other direction.
	pub fn flip_face(&mut self, f: u32) {
		let c = self.behind(f);
		let v: Vec<u32> = c.iter().map(|&c| self.cv[c as usize]).collect();
		self.set_face(f, &v, |i| Src::Copy(c[i]));
		let r = self.corners(f);
		if let Some(AttrData::Vec3(b)) = self.cols[3].iter_mut().find(|c| c.name == attr::NORMAL).map(|c| &mut c.data) {
			b.make_mut()[r.start as usize..r.end as usize].iter_mut().for_each(|n| *n = -*n);
		}
	}

	// ---- taking away
	/// Remove a face; its edges and vertices stay.
	pub fn kill_face(&mut self, f: u32) {
		if self.fdead[f as usize] != 0 {
			return;
		}
		for c in self.corners(f) {
			self.unlink(c);
		}
		self.fdead[f as usize] = 1;
		self.dead[2] += 1;
	}
	/// Remove an edge and the faces on it.
	pub fn kill_edge(&mut self, e: u32) {
		if self.edead[e as usize] != 0 {
			return;
		}
		while self.e_head[e as usize] != NIL {
			self.kill_face(self.cf[self.e_head[e as usize] as usize]);
		}
		for k in 0..2 {
			let v = self.ev[e as usize][k];
			let n = self.e_next[e as usize][k];
			if self.v_head[v as usize] == e {
				self.v_head[v as usize] = n;
				continue;
			}
			let mut x = self.v_head[v as usize];
			loop {
				let s = (self.ev[x as usize][0] != v) as usize;
				if self.e_next[x as usize][s] == e {
					self.e_next[x as usize][s] = n;
					break;
				}
				x = self.e_next[x as usize][s];
			}
		}
		self.edead[e as usize] = 1;
		self.dead[1] += 1;
	}
	/// Remove a vertex with its edges and faces.
	pub fn kill_vert(&mut self, v: u32) {
		if self.vdead[v as usize] != 0 {
			return;
		}
		while self.v_head[v as usize] != NIL {
			self.kill_edge(self.v_head[v as usize]);
		}
		self.vdead[v as usize] = 1;
		self.dead[0] += 1;
	}
	/// Remove these edges when no face uses them, then their vertices when no edge does.
	pub fn drop_loose(&mut self, edges: impl IntoIterator<Item = u32>) {
		for e in edges {
			if self.e_ok(e) && self.e_head[e as usize] == NIL {
				let [a, b] = self.ev[e as usize];
				self.kill_edge(e);
				for v in [a, b] {
					if self.v_head[v as usize] == NIL {
						self.kill_vert(v);
					}
				}
			}
		}
	}
	/// Remove faces and everything only they used.
	pub fn drop_faces(&mut self, faces: &[u32]) {
		let mut e: Vec<u32> = faces.iter().flat_map(|&f| self.face_edges(f).to_vec()).collect();
		faces.iter().for_each(|&f| self.kill_face(f));
		e.sort_unstable();
		e.dedup();
		self.drop_loose(e);
	}

	// ---- small operations everything else is made of
	/// Cut an edge at `t` (0 at its first end). Faces get one more corner. Returns the new vertex; the edge keeps its first end.
	pub fn split_edge(&mut self, e: u32, t: f32) -> u32 {
		let [a, b] = self.ev[e as usize];
		let v = self.lerp_vert(a, b, t);
		self.split_edge_at(e, v);
		v
	}
	/// Put an existing vertex into an edge.
	pub fn split_edge_at(&mut self, e: u32, v: u32) {
		let [a, b] = self.ev[e as usize];
		let (pa, pb, p) = (self.co[a as usize], self.co[b as usize], self.co[v as usize]);
		let t = ((p - pa).dot(pb - pa) / (pb - pa).length_squared().max(1e-30)).clamp(0.0, 1.0);
		let (e1, e2) = (self.add_edge_like(a, v, e), self.add_edge_like(v, b, e));
		for x in [e1, e2] {
			(self.esel[x as usize], self.ehide[x as usize]) = (self.esel[e as usize], self.ehide[e as usize]);
		}
		let cs: Vec<u32> = self.corners_of(e).collect();
		for c in cs {
			let f = self.cf[c as usize];
			let mut vs = Vec::with_capacity(self.size(f) + 1);
			let mut from = Vec::with_capacity(self.size(f) + 1);
			for k in self.corners(f) {
				vs.push(self.cv[k as usize]);
				from.push(Src::Copy(k));
				if k == c {
					let n = self.next(k);
					vs.push(v);
					from.push(Src::Mix(k, n, if self.cv[k as usize] == a { t } else { 1.0 - t }));
				}
			}
			self.set_face(f, &vs, |i| from[i]);
		}
		self.kill_edge(e);
	}
	/// Cut a face along a line between two of its corners. Returns the new face (it runs from `b` to `a`) and the edge.
	pub fn split_face(&mut self, a: u32, b: u32) -> Option<(u32, u32)> {
		let f = self.cf[a as usize];
		if f != self.cf[b as usize] || a == b || self.next(a) == b || self.next(b) == a {
			return None;
		}
		let walk = |from: u32, to: u32| {
			let mut l = vec![from];
			let mut c = from;
			while c != to {
				c = self.next(c);
				l.push(c);
			}
			l
		};
		let (p, q) = (walk(a, b), walk(b, a));
		let vs = |l: &[u32]| l.iter().map(|&c| self.cv[c as usize]).collect::<Vec<_>>();
		let (pv, qv) = (vs(&p), vs(&q));
		if self.find_edge(pv[0], qv[0]).is_some_and(|e| self.faces_of(e).any(|x| x != f)) {
			return None;
		}
		let g = self.add_face(&qv, f, |i| Src::Copy(q[i]))?;
		(self.fsel[g as usize], self.fhide[g as usize]) = (self.fsel[f as usize], self.fhide[f as usize]);
		self.set_face(f, &pv, |i| Src::Copy(p[i]));
		let e = self.find_edge(pv[0], qv[0])?;
		Some((g, e))
	}
	/// Take away the edges between faces, making them one. Holds only for groups that form a disk.
	pub fn join_faces(&mut self, group: &[u32]) -> Option<u32> {
		let keep = *group.first()?;
		if group.len() == 1 {
			return Some(keep);
		}
		let inside: rustc_hash::FxHashSet<u32> = group.iter().copied().collect();
		// corners on the outline, by the vertex they start at
		let mut out: rustc_hash::FxHashMap<u32, u32> = Default::default();
		let mut first = NIL;
		for &f in group {
			for c in self.corners(f) {
				let e = self.ce[c as usize];
				if self.corners_of(e).filter(|&k| inside.contains(&self.cf[k as usize])).count() == 1 {
					if out.insert(self.cv[c as usize], c).is_some() {
						return None;
					}
					first = if first == NIL { c } else { first };
				}
			}
		}
		let mut ring = Vec::with_capacity(out.len());
		let mut c = first;
		if first == NIL {
			return None;
		}
		loop {
			ring.push(c);
			c = *out.get(&self.cv[self.next(c) as usize])?;
			if c == first {
				break;
			}
			if ring.len() > out.len() {
				return None;
			}
		}
		if ring.len() != out.len() || ring.len() < 3 {
			return None;
		}
		let old: Vec<u32> = group.iter().flat_map(|&f| self.face_edges(f).to_vec()).collect();
		let vs: Vec<u32> = ring.iter().map(|&c| self.cv[c as usize]).collect();
		if !self.set_face(keep, &vs, |i| Src::Copy(ring[i])) {
			return None;
		}
		group[1..].iter().for_each(|&f| self.kill_face(f));
		self.drop_loose(old);
		Some(keep)
	}
	/// Remove a vertex that has exactly two edges, joining them.
	pub fn dissolve_two(&mut self, v: u32) -> bool {
		let es: Vec<u32> = self.edges_of(v).take(3).collect();
		if es.len() != 2 {
			return false;
		}
		let (a, b) = (self.other(es[0], v), self.other(es[1], v));
		if a == b {
			return false;
		}
		let mut fs: Vec<u32> = self.corners_at(v).map(|c| self.cf[c as usize]).collect();
		fs.sort_unstable();
		fs.dedup();
		if fs.iter().any(|&f| self.size(f) <= 3) {
			return false;
		}
		let e = self.add_edge_like(a, b, es[0]);
		self.esel[e as usize] |= self.esel[es[0] as usize] & self.esel[es[1] as usize];
		for f in fs {
			let cs: Vec<u32> = self.corners(f).filter(|&c| self.cv[c as usize] != v).collect();
			let vs: Vec<u32> = cs.iter().map(|&c| self.cv[c as usize]).collect();
			self.set_face(f, &vs, |i| Src::Copy(cs[i]));
		}
		self.kill_vert(v);
		true
	}
	/// Move everything on `from` over to `to`. Faces that collapse disappear, edges that become equal are joined.
	pub fn weld(&mut self, from: u32, to: u32) {
		if from == to || !self.v_ok(from) || !self.v_ok(to) {
			return;
		}
		let mut fs: Vec<u32> = self.corners_at(from).map(|c| self.cf[c as usize]).collect();
		fs.sort_unstable();
		fs.dedup();
		let es: Vec<u32> = self.edges_of(from).collect();
		for &e in &es {
			let o = self.other(e, from);
			if o != to {
				let k = self.add_edge_like(to, o, e);
				self.esel[k as usize] |= self.esel[e as usize];
			}
		}
		for f in fs {
			let mut vs: Vec<u32> = Vec::new();
			let mut src = Vec::new();
			for c in self.corners(f) {
				let v = if self.cv[c as usize] == from { to } else { self.cv[c as usize] };
				if vs.last() != Some(&v) {
					vs.push(v);
					src.push(c);
				}
			}
			while vs.len() > 1 && vs.first() == vs.last() {
				vs.pop();
				src.pop();
			}
			if self.find_face(&vs).is_some_and(|x| x != f && vs.len() > 2) || !self.set_face(f, &vs, |i| Src::Copy(src[i])) {
				self.kill_face(f);
			}
		}
		self.kill_vert(from);
	}

	// ---- selection
	pub fn clear_selection(&mut self) {
		self.vsel.fill(0);
		self.esel.fill(0);
		self.fsel.fill(0);
	}
	pub fn select_face(&mut self, f: u32) {
		self.fsel[f as usize] = 1;
		for c in self.corners(f) {
			self.vsel[self.cv[c as usize] as usize] = 1;
			self.esel[self.ce[c as usize] as usize] = 1;
		}
	}
	pub fn select_edge(&mut self, e: u32) {
		self.esel[e as usize] = 1;
		for v in self.ev[e as usize] {
			self.vsel[v as usize] = 1;
		}
	}
	/// Select edges and faces all of whose vertices are selected.
	pub fn select_from_verts(&mut self) {
		for e in 0..self.ev.len() {
			self.esel[e] = (self.edead[e] == 0 && self.ev[e].iter().all(|&v| self.vsel[v as usize] != 0)) as u8;
		}
		for f in 0..self.fr.len() {
			self.fsel[f] = (self.fdead[f] == 0 && self.face_verts(f as u32).iter().all(|&v| self.vsel[v as usize] != 0)) as u8;
		}
	}
	/// Faces all of whose edges are selected.
	pub fn select_faces_from_edges(&mut self) {
		for f in 0..self.fr.len() {
			self.fsel[f] = (self.fdead[f] == 0 && self.face_edges(f as u32).iter().all(|&e| self.esel[e as usize] != 0)) as u8;
		}
	}
}

/// A run of edges: vertices in order, and whether the last one joins the first.
#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
	pub verts: Vec<u32>,
	pub edges: Vec<u32>,
	pub closed: bool,
}
impl Topo {
	/// Sort edges into runs. Runs end at vertices where not exactly two of the given edges meet.
	pub fn chains(&self, edges: &[u32]) -> Vec<Chain> {
		let mut at: rustc_hash::FxHashMap<u32, Vec<u32>> = Default::default();
		for &e in edges {
			for v in self.ev[e as usize] {
				at.entry(v).or_default().push(e);
			}
		}
		let mut used: rustc_hash::FxHashSet<u32> = Default::default();
		let mut out = Vec::new();
		let mut run = |from: u32, e: u32, used: &mut rustc_hash::FxHashSet<u32>| {
			let mut c = Chain { verts: vec![from], edges: Vec::new(), closed: false };
			let (mut v, mut e) = (from, e);
			while used.insert(e) {
				c.edges.push(e);
				v = self.other(e, v);
				if v == from {
					c.closed = true;
					break;
				}
				c.verts.push(v);
				let l = &at[&v];
				if l.len() != 2 {
					break;
				}
				e = if l[0] == e { l[1] } else { l[0] };
			}
			out.push(c);
		};
		for &e in edges {
			for v in self.ev[e as usize] {
				if at[&v].len() != 2 {
					for &x in &at[&v] {
						if !used.contains(&x) {
							run(v, x, &mut used);
						}
					}
				}
			}
		}
		for &e in edges {
			if !used.contains(&e) {
				run(self.ev[e as usize][0], e, &mut used);
			}
		}
		out
	}
	/// Next edge of an edge loop beyond vertex `v`: straight on through a crossing of four, or along the border.
	pub fn loop_step(&self, e: u32, v: u32) -> Option<u32> {
		let n = self.sides(e);
		if n == 1 {
			let mut it = self.edges_of(v).filter(|&x| x != e && self.sides(x) == 1);
			let r = it.next();
			return if it.next().is_some() { None } else { r };
		}
		if n == 0 {
			let mut it = self.edges_of(v).filter(|&x| x != e);
			let r = it.next();
			return if it.next().is_some() { None } else { r };
		}
		if n != 2 || self.valence(v) != 4 {
			return None;
		}
		let near: Vec<u32> = self.faces_of(e).collect();
		let mut it = self.edges_of(v).filter(|&x| x != e && self.sides(x) == 2 && !self.faces_of(x).any(|f| near.contains(&f)));
		let r = it.next();
		if it.next().is_some() { None } else { r }
	}
	/// The whole edge loop an edge lies on.
	pub fn edge_loop(&self, e: u32) -> Vec<u32> {
		let mut out = vec![e];
		for (k, start) in self.ev[e as usize].into_iter().enumerate() {
			let (mut x, mut v) = (e, start);
			while let Some(n) = self.loop_step(x, v) {
				if n == e {
					return out;
				}
				if out.contains(&n) && out.len() < 64 || out.len() > self.ev.len() {
					break;
				}
				out.push(n);
				v = self.other(n, v);
				x = n;
			}
			if k == 0 {
				out.reverse();
			}
		}
		out
	}
	/// Corner across a quad.
	pub fn across(&self, c: u32) -> Option<u32> {
		(self.size(self.cf[c as usize]) == 4).then(|| self.next(self.next(c)))
	}
	/// Edges crossed when walking over quads: a ring, with the corner that was entered on every step. `closed` when it
	/// comes back to its start.
	pub fn edge_ring(&self, e: u32) -> (Vec<u32>, bool) {
		let mut out = vec![e];
		let mut seen: rustc_hash::FxHashSet<u32> = [e].into_iter().collect();
		let cs: Vec<u32> = self.corners_of(e).collect();
		if cs.len() > 2 {
			return (out, false);
		}
		for (k, &c) in cs.iter().enumerate() {
			let mut c = c;
			while let Some(o) = self.across(c) {
				let x = self.ce[o as usize];
				if x == e {
					return (out, true);
				}
				if !seen.insert(x) {
					break;
				}
				out.push(x);
				match self.pair(x) {
					Some((p, q)) => c = if p == o { q } else { p },
					None => break,
				}
			}
			if k == 0 {
				out.reverse();
			}
		}
		(out, false)
	}
	/// Faces reached from one face without crossing an edge `stop` holds for.
	pub fn flood(&self, start: u32, seen: &mut [bool], stop: &dyn Fn(u32) -> bool) -> Vec<u32> {
		let mut out = vec![start];
		seen[start as usize] = true;
		let mut i = 0;
		while i < out.len() {
			for c in self.corners(out[i]) {
				let e = self.ce[c as usize];
				if stop(e) {
					continue;
				}
				for f in self.faces_of(e) {
					if !seen[f as usize] {
						seen[f as usize] = true;
						out.push(f);
					}
				}
			}
			i += 1;
		}
		out
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::prim;
	#[test]
	fn nothing_changes_on_a_round_trip() {
		for m in crate::testing::zoo() {
			let n = Topo::new(&m).finish();
			n.check().unwrap();
			assert_eq!(m.positions, n.positions);
			assert_eq!(m.corner_verts, n.corner_verts);
			assert_eq!(m.corner_edges, n.corner_edges);
			assert_eq!(m.edges, n.edges);
			assert_eq!(m.attrs, n.attrs, "{}", m.name);
		}
	}
	#[test]
	fn small_operations_keep_the_mesh_whole() {
		let mut t = Topo::new(&prim::cube(2.0));
		let v = t.split_edge(0, 0.25);
		let f = t.corners_at(v).map(|c| t.cf[c as usize]).next().unwrap();
		let c = t.corners(f).find(|&c| t.cv[c as usize] == v).unwrap();
		let far = t.next(t.next(t.next(c)));
		let (g, e) = t.split_face(c, far).unwrap();
		assert!(t.f_ok(g) && t.sides(e) == 2);
		let m = t.clone().finish();
		m.check().unwrap();
		assert_eq!((m.verts(), m.edges.len(), m.faces()), (9, 14, 7));
		assert!((crate::testing::volume(&m) - 8.0).abs() < 1e-5);
		t.join_faces(&[f, g]).unwrap();
		assert!(t.dissolve_two(v));
		let m = t.clone().finish();
		m.check().unwrap();
		assert_eq!((m.verts(), m.edges.len(), m.faces()), (8, 12, 6));
		t.weld(0, 1);
		let m = t.finish();
		m.check().unwrap();
		assert_eq!((m.verts(), m.edges.len(), m.faces()), (7, 11, 6));
	}
	#[test]
	fn loops_and_rings() {
		let t = Topo::new(&prim::torus(1.0, 0.25, 12, 8));
		let l = t.edge_loop(0);
		assert!(l.len() == 12 || l.len() == 8);
		let (r, closed) = t.edge_ring(0);
		assert!(closed && r.len() + l.len() == 20);
		let g = Topo::new(&prim::grid(2.0, 5, 4));
		let border: Vec<u32> = g.edges().filter(|&e| g.is_boundary(e)).collect();
		assert_eq!(border.len(), 18);
		let c = g.chains(&border);
		assert!(c.len() == 1 && c[0].closed && c[0].verts.len() == 18);
	}
}
