//! Sculpting: the mesh of the active object as brushes see it. It stays in memory between strokes and goes back into the
//! document in parts.
mod anchored;
pub mod brush;
mod cloth;
pub mod cmd;
mod dyntopo;
pub mod masks;
pub mod ops;
#[cfg(test)]
mod tests;

use crate::multires::{self, Frame};
use crate::pool::Pool;
use crate::shape::Shape;
use anyhow::{Result, anyhow, bail};
use brush::Refine;
use dyntopo::{Topology, Work};
use glam::Vec3;
use r3d_core::{AttrData, Buf, Document, Domain, Id, Mesh, Mode, Modifier, Object, Session, Value, attr};
use r3d_geom::{normals, tri};
use rayon::prelude::*;

/// Which positions a stroke changes.
#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
	Base,
	/// a shape key
	Key(String),
	/// a level of a multiresolution mesh, from 1
	Level(usize),
}

/// Arrays this was made from: the same ones mean nothing changed.
#[derive(Default)]
struct Seen {
	cv: Buf<u32>,
	off: Buf<u32>,
	pos: Buf<Vec3>,
	mask: usize,
	sets: usize,
	hidden: usize,
}
pub struct Sculpt {
	pub mesh: Id<Mesh>,
	pub object: Id<Object>,
	pub goal: Goal,
	fine: Option<Fine>,
	pub shape: Shape,
	seen: Seen,
	pos: Pool<Vec3>,
	nrm: Pool<u32>,
	mask: Pool<f32>,
	sets: Pool<i32>,
	marks: Option<(Vec<f32>, Vec<i32>)>,
	topo: Option<Topology>,
	/// the whole surface is smooth, so the picture can use the normals of the brushes
	soft: bool,
}
/// A level of a multiresolution mesh.
struct Fine {
	level: usize,
	/// its topology and the attributes for the picture
	mesh: Mesh,
	frames: Vec<Frame>,
	disp: Pool<Vec3>,
	/// face of the coarse mesh
	top: Vec<u32>,
	/// coarse positions and the levels below: other ones mean that everything has to be made anew
	under: Vec<Buf<Vec3>>,
}
fn under(m: &Mesh, level: usize) -> Vec<Buf<Vec3>> {
	std::iter::once(&m.positions).chain(&m.multires.levels[..level - 1]).cloned().collect()
}
/// Meshes that were sculpted lately.
#[derive(Default)]
struct Bench(Vec<Sculpt>);

fn attr_key(m: &Mesh, n: &str) -> usize {
	m.attrs.get(n).map_or(0, |a| a.data.key())
}
/// What brushes change on an object: a level, a shape key or the mesh itself.
pub fn goal(o: &Object, m: &Mesh) -> Goal {
	if let Some((_, l)) = multires::on(o).filter(|l| l.1 > 0) {
		let n = l.min(multires::usable(m));
		if n > 0 {
			return Goal::Level(n);
		}
	}
	match m.shape_keys.iter().position(|k| k.name == m.active_shape) {
		Some(i) if i > 0 => Goal::Key(m.active_shape.clone()),
		_ => Goal::Base,
	}
}
fn positions<'a>(m: &'a Mesh, g: &Goal) -> &'a Buf<Vec3> {
	match g {
		Goal::Key(n) => m.shape_keys.iter().find(|k| k.name == *n).map_or(&m.positions, |k| &k.positions),
		Goal::Level(n) => &m.multires.levels[*n - 1],
		Goal::Base => &m.positions,
	}
}
/// How sculpt mode shows an object: what the brushes work on, without modifiers and without other shape keys.
pub fn shown(doc: &mut Document, o: Id<Object>) {
	let Some((ob, id)) = doc.objects.get(o).and_then(|o| Some((o, o.data_id::<Mesh>()?))) else { return };
	let Some(m) = doc.meshes.get(id) else { return };
	let g = goal(ob, m);
	let level = if let Goal::Level(n) = g { n as i64 } else { 0 };
	let show = |k: &Modifier| k.kind == multires::KIND && level > 0;
	if ob.modifiers.iter().any(|k| k.show_viewport && (!show(k) || k.params.get("levels").and_then(|v| v.as_i64()) != Some(level))) {
		for k in &mut doc.objects.get_mut(o).unwrap().modifiers {
			k.show_viewport = show(k);
			if k.show_viewport {
				k.params.insert("levels".into(), Value::from(level));
			}
		}
	}
	let m = doc.meshes.get(id).unwrap();
	if !m.shape_keys.is_empty() {
		let p = if level > 0 { m.positions.clone() } else { positions(m, &g).clone() };
		let m = doc.meshes.get_mut(id).unwrap();
		m.positions = p;
		m.shape_keys.clear();
	}
}

/// The active mesh object, or the one named.
pub fn target(s: &Session, name: &str) -> Result<(Id<Object>, Id<Mesh>)> {
	let o = s.object(name)?;
	let m = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).ok_or_else(|| anyhow!("'{}' is not a mesh", s.doc.objects.get(o).map_or("", |o| &o.name)))?;
	Ok((o, m))
}

impl Sculpt {
	pub fn new(object: &Object, o: Id<Object>, id: Id<Mesh>, m: &Mesh, goal: Goal) -> Sculpt {
		let (fine, shape, p) = match goal {
			Goal::Level(n) => {
				let (mut mesh, frames) = multires::smoothed(m, n, &multires::options(&object.modifiers[multires::on(object).unwrap().0].params));
				let d = m.multires.levels[n - 1].clone();
				mesh.positions = multires::displace(&frames, &d).into();
				let top = multires::origins(m, n);
				if let Some(h) = hidden(m) {
					mesh.set_attr(attr::HIDE_FACE, Domain::Face, AttrData::Bool(top.iter().map(|f| h[*f as usize]).collect()));
				}
				let s = Shape::new(&mesh, &mesh.positions);
				let mut disp = Pool::default();
				disp.adopt(&d);
				(Some(Fine { level: n, mesh, frames, disp, top, under: under(m, n) }), s, d)
			}
			_ => {
				let p = positions(m, &goal).clone();
				(None, Shape::new(m, &p), p)
			}
		};
		let mut s = Sculpt {
			mesh: id,
			object: o,
			shape,
			goal,
			seen: Seen { cv: m.corner_verts.clone(), off: m.face_offsets.clone(), ..Default::default() },
			pos: Pool::default(),
			nrm: Pool::default(),
			mask: Pool::default(),
			sets: Pool::default(),
			marks: None,
			topo: None,
			soft: false,
			fine,
		};
		s.pos.adopt(s.fine.as_ref().map_or(&p, |f| &f.mesh.positions));
		s.nrm.touch_all();
		s.look(m, p);
		s
	}
	fn mask_of<'a>(&self, m: &'a Mesh) -> Option<&'a Buf<f32>> {
		if self.fine.is_some() { Some(&m.multires.mask) } else { m.floats(attr::MASK) }.filter(|x| x.len() == self.shape.verts())
	}
	fn look(&mut self, m: &Mesh, pos: Buf<Vec3>) {
		self.seen.pos = pos;
		(self.seen.mask, self.seen.sets, self.seen.hidden) = (self.mask_of(m).map_or(0, |b| b.key()), attr_key(m, attr::FACE_SET), attr_key(m, attr::HIDE_FACE));
		self.soft = smooth(m);
	}
	/// Take the sculpted mesh out of the drawer, up to date with the document.
	pub fn open(s: &mut Session, o: Id<Object>, id: Id<Mesh>) -> Result<Sculpt> {
		let m = s.doc.meshes.get(id).ok_or_else(|| anyhow!("the mesh is gone"))?.clone();
		if m.faces() == 0 {
			bail!("the mesh has no faces to sculpt");
		}
		let goal = goal(s.doc.objects.get(o).unwrap(), &m);
		let b = &mut s.ext::<Bench>().0;
		let has = b.iter().position(|x| x.mesh == id && x.object == o).map(|i| b.remove(i));
		let fits = |x: &Sculpt| {
			let same = x.goal == goal && x.seen.cv.same(&m.corner_verts) && x.seen.off.same(&m.face_offsets);
			same && x.fine.as_ref().is_none_or(|f| { let u = under(&m, f.level); u.len() == f.under.len() && u.iter().zip(&f.under).all(|(a, b)| a.same(b)) })
		};
		Ok(match has.filter(fits) {
			Some(mut x) => {
				x.follow(&m);
				x
			}
			None => Sculpt::new(s.doc.objects.get(o).unwrap(), o, id, &m, goal),
		})
	}
	/// Back into the drawer.
	pub fn close(self, s: &mut Session) {
		let b = &mut s.ext::<Bench>().0;
		b.push(self);
		if b.len() > 2 {
			b.remove(0);
		}
	}
	/// Take over what others changed: undo, commands of edit mode.
	fn follow(&mut self, m: &Mesh) {
		let p = positions(m, &self.goal).clone();
		if !p.same(&self.seen.pos) {
			const PART: usize = 4096;
			let (now, seen) = (&self.shape.pos, &self.seen.pos);
			let l: Vec<(u32, Vec3)> = match &self.fine {
				Some(f) => p.par_chunks(PART).zip(seen.par_chunks(PART)).enumerate().filter(|(_, (a, b))| a != b).flat_map_iter(|(k, (a, b))| a.iter().zip(b).enumerate().filter(|x| x.1.0 != x.1.1).map(move |(i, x)| ((k * PART + i) as u32, f.frames[k * PART + i].place(*x.0)))).collect(),
				None => p.par_chunks(PART).zip(now.par_chunks(PART)).enumerate().filter(|(_, (a, b))| a != b).flat_map_iter(|(k, (a, b))| a.iter().zip(b).enumerate().filter(|x| x.1.0 != x.1.1).map(move |(i, x)| ((k * PART + i) as u32, *x.0))).collect(),
			};
			self.put(&l);
			match &mut self.fine {
				Some(f) => f.disp.adopt(&p),
				None => self.pos.adopt(&p),
			}
		}
		let mask = self.mask_of(m).map(|b| (b.key(), b.clone()));
		if mask.as_ref().map_or(0, |b| b.0) != self.seen.mask {
			self.shape.mask = mask.map(|b| b.1.to_vec()).unwrap_or_default();
			self.mask = Pool::default();
			if let Some(f) = &mut self.fine {
				f.mesh.attrs.remove(attr::MASK);
			}
			self.mask.touch_all();
		}
		if attr_key(m, attr::FACE_SET) != self.seen.sets {
			self.shape.sets = self.sets_of(m);
			self.sets = Pool::default();
			self.sets.touch_all();
		}
		if attr_key(m, attr::HIDE_FACE) != self.seen.hidden {
			let h = hidden(m).cloned();
			self.shape.hidden = match (&self.fine, h) {
				(Some(f), Some(h)) => f.top.iter().map(|k| h[*k as usize]).collect(),
				(_, h) => h.map(|h| h.to_vec()).unwrap_or_default(),
			};
			if let Some(f) = &mut self.fine {
				f.mesh.attrs.remove(attr::HIDE_FACE);
				if !self.shape.hidden.is_empty() {
					f.mesh.set_attr(attr::HIDE_FACE, Domain::Face, AttrData::Bool(self.shape.hidden.clone().into()));
				}
			}
		}
		self.look(m, p);
	}
	fn sets_of(&self, m: &Mesh) -> Vec<i32> {
		let l = m.ints(attr::FACE_SET).filter(|x| x.len() == m.faces());
		match (&self.fine, l) {
			(Some(f), Some(l)) => f.top.iter().map(|k| l[*k as usize]).collect(),
			(_, l) => l.map(|x| x.to_vec()).unwrap_or_default(),
		}
	}
	/// Bring the document up to date. `done`: the stroke is over.
	pub fn write(&mut self, doc: &mut Document, done: bool) {
		if self.fine.is_some() {
			return self.write_fine(doc, done);
		}
		let Some(m) = doc.meshes.get(self.mesh) else { return };
		let (mut pos, mut mask, mut sets) = (None, None, None);
		let sh = &self.shape;
		// triangles came and went: every array has another length
		let all = self.topo.as_ref().is_some_and(|t| t.changed);
		if all || self.pos.changed() {
			pos = Some(self.pos.publish(sh.pos.len(), |i| sh.pos[i]));
		}
		if (all || self.mask.changed()) && !sh.mask.is_empty() {
			mask = Some(self.mask.publish(sh.mask.len(), |i| sh.mask[i]));
		}
		if (all || self.sets.changed()) && !sh.sets.is_empty() {
			sets = Some(self.sets.publish(sh.sets.len(), |i| sh.sets[i]));
		}
		// moving the basis takes the other shape keys along
		let mut carry: Vec<(u32, Vec3)> = Vec::new();
		if done && self.goal == Goal::Base && !m.shape_keys.is_empty() {
			for l in (0..sh.leaves.len() as u32).filter(|l| sh.is_kept(*l)) {
				carry.extend(sh.leaves[l as usize].verts.iter().map(|v| (*v, sh.pos[*v as usize] - sh.old(*v))).filter(|x| x.1 != Vec3::ZERO));
			}
		}
		if pos.is_none() && mask.is_none() && sets.is_none() && carry.is_empty() {
			return;
		}
		let m = doc.meshes.get_mut(self.mesh).unwrap();
		if let Some(t) = &mut self.topo {
			let new = t.changed;
			(self.seen.cv, self.seen.off) = t.write(sh, m);
			if new && !sh.hidden.is_empty() {
				m.set_attr(attr::HIDE_FACE, Domain::Face, AttrData::Bool(sh.hidden.clone().into()));
				self.seen.hidden = attr_key(m, attr::HIDE_FACE);
			}
		}
		if let Some(p) = &pos
			&& self.soft
		{
			let n = self.nrm.publish(sh.nrm.len(), |i| normals::oct(sh.nrm[i]));
			tri::lend(p.clone(), m.corner_verts.clone(), n);
		}
		if let Some(p) = pos {
			self.seen.pos = p.clone();
			match &self.goal {
				Goal::Key(n) => {
					if let Some(k) = m.shape_keys.iter_mut().find(|k| k.name == *n) {
						k.positions = p;
					}
				}
				_ => m.positions = p,
			}
		}
		if !carry.is_empty() {
			for k in &mut m.shape_keys {
				let p = k.positions.make_mut();
				carry.iter().for_each(|(v, d)| p[*v as usize] += *d);
			}
		}
		if let Some(x) = mask {
			self.seen.mask = x.key();
			m.set_attr(attr::MASK, Domain::Vertex, AttrData::F32(x));
		}
		if let Some(x) = sets {
			self.seen.sets = x.key();
			m.set_attr(attr::FACE_SET, Domain::Face, AttrData::I32(x));
		}
		m.attrs.remove(attr::NORMAL);
	}
	fn write_fine(&mut self, doc: &mut Document, done: bool) {
		let (Some(m), Some(f)) = (doc.meshes.get(self.mesh), &mut self.fine) else { return };
		if !(self.pos.changed() || self.mask.changed() || self.sets.changed()) {
			return;
		}
		let new_sets = self.sets.changed();
		let mut coarse = None;
		if done && new_sets && !self.shape.sets.is_empty() {
			// the coarse face has one set: the one drawn on any of its parts
			let mut l = m.ints(attr::FACE_SET).filter(|x| x.len() == m.faces()).map_or_else(|| vec![1; m.faces()], |x| x.to_vec());
			let old = l.clone();
			self.shape.sets.iter().zip(&f.top).filter(|(s, t)| **s != old[**t as usize]).for_each(|(s, t)| l[*t as usize] = *s);
			self.shape.sets.iter_mut().zip(&f.top).for_each(|(s, t)| *s = l[*t as usize]);
			self.sets.touch_all();
			coarse = Some(l);
		}
		let sh = &self.shape;
		let m = doc.meshes.get_mut(self.mesh).unwrap();
		if self.pos.changed() {
			let p = self.pos.publish(sh.pos.len(), |i| sh.pos[i]);
			if self.soft {
				let n = self.nrm.publish(sh.nrm.len(), |i| normals::oct(sh.nrm[i]));
				tri::lend(p.clone(), f.mesh.corner_verts.clone(), n);
			}
			f.mesh.positions = p;
			let d = f.disp.publish(sh.pos.len(), |i| f.frames[i].local(sh.pos[i]));
			self.seen.pos = d.clone();
			m.multires.levels[f.level - 1] = d;
		}
		if self.mask.changed() && !sh.mask.is_empty() {
			let x = self.mask.publish(sh.mask.len(), |i| sh.mask[i]);
			self.seen.mask = x.key();
			f.mesh.set_attr(attr::MASK, Domain::Vertex, AttrData::F32(x.clone()));
			m.multires.mask = x;
		}
		if new_sets && !sh.sets.is_empty() {
			f.mesh.set_attr(attr::FACE_SET, Domain::Face, AttrData::I32(self.sets.publish(sh.sets.len(), |i| sh.sets[i])));
		}
		if let Some(l) = coarse {
			m.set_attr(attr::FACE_SET, Domain::Face, AttrData::I32(l.into()));
			self.seen.sets = attr_key(m, attr::FACE_SET);
		}
		multires::hand_over(m, f.level, &f.mesh);
	}

	// ---- changes
	pub fn put(&mut self, l: &[(u32, Vec3)]) {
		let n = self.shape.put(l);
		l.iter().for_each(|x| self.pos.touch(x.0 as usize));
		if let Some(f) = &mut self.fine {
			l.iter().for_each(|x| f.disp.touch(x.0 as usize));
		}
		n.iter().for_each(|v| self.nrm.touch(*v as usize));
	}
	pub fn need_mask(&mut self) {
		if self.shape.mask.is_empty() {
			self.shape.mask = vec![0.0; self.shape.verts()];
			self.mask.touch_all();
		}
	}
	pub fn put_mask(&mut self, l: &[(u32, f32)]) {
		self.need_mask();
		for (v, m) in l {
			self.shape.mask[*v as usize] = *m;
			self.mask.touch(*v as usize);
		}
	}
	pub fn put_whole_mask(&mut self, m: Vec<f32>) {
		self.shape.mask = m;
		self.mask.touch_all();
	}
	pub fn set_faces(&mut self, l: &[u32], id: i32) {
		if l.is_empty() {
			return;
		}
		if self.shape.sets.is_empty() {
			self.shape.sets = vec![1; self.shape.faces()];
			self.sets.touch_all();
		}
		for f in l {
			self.shape.sets[*f as usize] = id;
			self.sets.touch(*f as usize);
		}
	}
	pub fn put_whole_sets(&mut self, l: Vec<i32>) {
		self.shape.sets = l;
		self.sets.touch_all();
	}
	/// A number no face set has.
	pub fn new_set(&self) -> i32 {
		self.shape.sets.par_iter().copied().max().unwrap_or(1).max(1) + 1
	}
	fn save_marks(&mut self) {
		self.marks = Some((self.shape.mask.clone(), self.shape.sets.clone()));
	}
	fn restore_marks(&mut self) {
		if let Some((m, f)) = self.marks.clone() {
			if m != self.shape.mask {
				self.put_whole_mask(m);
			}
			if f != self.shape.sets {
				self.put_whole_sets(f);
			}
		}
	}
	/// Get ready for triangles that come and go.
	pub fn make_dynamic(&mut self, doc: &Document) -> Result<()> {
		let m = doc.meshes.get(self.mesh).ok_or_else(|| anyhow!("the mesh is gone"))?;
		if !self.shape.off.is_empty() {
			bail!("dynamic topology needs a mesh of triangles");
		}
		if !matches!(self.goal, Goal::Base | Goal::Key(_)) {
			bail!("dynamic topology does not work on a multiresolution mesh");
		}
		if !m.shape_keys.is_empty() {
			bail!("dynamic topology cannot keep shape keys: apply or remove them first");
		}
		if !self.topo.as_ref().is_some_and(|t| t.fits(m)) {
			self.topo = Some(Topology::new(m));
		}
		Ok(())
	}
	pub fn refine(&mut self, at: &[Vec3], r: f32, detail: f32, how: Refine) {
		if let Some(t) = &mut self.topo {
			Work::new(&mut self.shape, t, &mut self.pos, &mut self.nrm, &mut self.mask, &mut self.sets).refine(at, r, detail, how);
		}
	}
}
/// Every corner at a vertex has the same normal.
fn smooth(m: &Mesh) -> bool {
	!m.bools(attr::SHARP_FACE).is_some_and(|s| s.iter().any(|x| *x != 0)) && !m.bools(attr::SHARP_EDGE).is_some_and(|s| s.iter().any(|x| *x != 0))
}
fn hidden(m: &Mesh) -> Option<&Buf<u8>> {
	m.bools(attr::HIDE_FACE).filter(|x| x.len() == m.faces() && x.iter().any(|h| *h != 0))
}
pub fn on_mesh(s: &Session) -> Result<(), String> {
	s.active_mesh().map(|_| ()).map_err(|e| e.to_string())
}
pub fn in_sculpt_mode(s: &Session) -> Result<(), String> {
	if s.mode == Mode::Sculpt && s.active_mesh().is_ok() { Ok(()) } else { Err("this works in sculpt mode".into()) }
}
