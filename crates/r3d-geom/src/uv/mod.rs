//! Texture coordinates: laying surfaces flat, arranging the pieces, editing them.
//!
//! In edit mode the commands work on the selected faces of the active mesh, otherwise on whole objects. Of these faces
//! the corners marked in `.select_uv` are the selected coordinates; without that attribute all of them are.
use crate::flat::{Fans, corner_faces};
use anyhow::{Result, anyhow, bail};
use glam::{DVec2, Vec2};
use r3d_core::{AttrData, Domain, Id, Mesh, Mode, Object, ReflectEnum, Registry, Session, attr};
use rayon::prelude::*;
use serde_json::{Value as Json, json};

pub mod chart;
pub mod cut;
pub mod edit;
pub mod flatten;
pub mod pack;
pub mod project;
pub mod stats;

use chart::{Chart, Sides, Split};
use flatten::Method;
use pack::Turn;

/// One mesh with the coordinates that are worked on.
pub struct Work {
	pub object: Id<Object>,
	pub m: Mesh,
	/// face of every corner
	pub cf: Vec<u32>,
	/// faces taken part
	pub on: Vec<bool>,
	pub sides: Sides,
	pub name: String,
	pub uv: Vec<Vec2>,
	/// selected corners, of the faces taken part
	pub sel: Vec<bool>,
	/// the selection was changed and shall be stored
	pub picked: bool,
	pub pin: Vec<bool>,
	pub changed: bool,
	/// the selection of the mesh stands for that of the coordinates
	pub synced: bool,
}
/// Whether the scene wants coordinates to be selected together with the mesh.
pub fn synced(s: &Session) -> bool {
	s.doc.active_scene().tools.extra.get("uv_sync").and_then(|v| v.as_bool()).unwrap_or(false)
}
impl Work {
	/// All faces that are not hidden, with what is selected of the mesh.
	pub fn with_mesh(s: &Session, o: Id<Object>) -> Result<Work> {
		let mut w = Work::new(s, o, true)?;
		if let Some(h) = w.m.bools(attr::HIDE_FACE) {
			w.on = h.iter().map(|x| *x == 0).collect();
			w.sides = Sides::new(&w.m, &|f| w.on[f]);
		}
		let n = w.m.corners();
		w.sel = if s.doc.active_scene().tools.select_face {
			w.m.bools(attr::SEL_FACE).map_or_else(|| vec![false; n], |b| w.cf.iter().map(|f| b[*f as usize] != 0 && w.on[*f as usize]).collect())
		} else {
			w.m.bools(attr::SEL_VERT).map_or_else(|| vec![false; n], |b| (0..n).map(|c| b[w.m.corner_verts[c] as usize] != 0 && w.on[w.cf[c] as usize]).collect())
		};
		// neighbours at the same place come along, or the map would tear
		let t = w.twins();
		let mut on = vec![false; n];
		(0..n).filter(|&c| w.sel[c]).for_each(|c| on[t[c] as usize] = true);
		(0..n).for_each(|c| w.sel[c] = on[t[c] as usize] && w.on[w.cf[c] as usize]);
		w.synced = true;
		Ok(w)
	}
	pub fn new(s: &Session, o: Id<Object>, all: bool) -> Result<Work> {
		let ob = s.doc.objects.get(o).unwrap();
		let id = ob.data_id::<Mesh>().ok_or_else(|| anyhow!("{} is not a mesh", ob.name))?;
		let m = s.doc.meshes.get(id).unwrap().clone();
		let mut on = vec![true; m.faces()];
		if !all {
			let sel = m.bools(attr::SEL_FACE);
			let hid = m.bools(attr::HIDE_FACE);
			on = (0..m.faces()).map(|f| sel.is_some_and(|s| s[f] != 0) && hid.is_none_or(|h| h[f] == 0)).collect();
		}
		if !on.contains(&true) {
			bail!("{}", if m.faces() == 0 { format!("{} has no faces", ob.name) } else { "select the faces to work on".into() });
		}
		let name = if m.vec2s(&m.active_uv).is_some() { m.active_uv.clone() } else { m.uv_names().into_iter().next().unwrap_or_else(|| if m.active_uv.is_empty() { attr::UV.into() } else { m.active_uv.clone() }) };
		let uv = m.vec2s(&name).map_or_else(|| vec![Vec2::ZERO; m.corners()], |u| u.to_vec());
		let cf = corner_faces(&m);
		let own = m.bools(attr::SEL_UV);
		let sel = (0..m.corners()).map(|c| on[cf[c] as usize] && own.is_none_or(|s| s[c] != 0)).collect();
		let pin = m.bools(attr::PIN_UV).map_or_else(|| vec![false; m.corners()], |p| p.iter().map(|x| *x != 0).collect());
		let sides = Sides::new(&m, &|f| on[f]);
		Ok(Work { object: o, m, cf, on, sides, name, uv, sel, picked: false, pin, changed: false, synced: false })
	}
	/// Pieces whose coordinates hang together.
	pub fn islands(&self) -> Split {
		Split::by_uv(&self.m, &self.cf, &self.sides, &|f| self.on[f], &self.uv)
	}
	/// Islands with something selected; an error when there is none.
	pub fn chosen(&self, s: &Split) -> Result<Vec<usize>> {
		let l: Vec<usize> = (0..s.faces.len()).filter(|&k| self.corners(s, k).any(|c| self.sel[c])).collect();
		if l.is_empty() { Err(anyhow!("no coordinates are selected")) } else { Ok(l) }
	}
	pub fn corners<'a>(&'a self, s: &'a Split, k: usize) -> impl Iterator<Item = usize> + 'a {
		s.faces[k].iter().flat_map(|&f| self.m.face_range(f as usize))
	}
	/// Triangles of an island in the map.
	pub fn tris(&self, s: &Split, k: usize) -> Vec<[Vec2; 3]> {
		let mut out = Vec::new();
		let mut ear = r3d_core::EarClip::default();
		for &f in &s.faces[k] {
			let r = self.m.face_range(f as usize);
			let p = &self.uv[r.clone()];
			match r.len() {
				3 => out.push([p[0], p[1], p[2]]),
				4 => {
					let a = |i: usize, j: usize, k: usize| (p[j] - p[i]).perp_dot(p[k] - p[i]);
					if a(0, 1, 2) * a(0, 2, 3) >= 0.0 { out.extend([[p[0], p[1], p[2]], [p[0], p[2], p[3]]]) } else { out.extend([[p[1], p[2], p[3]], [p[1], p[3], p[0]]]) }
				}
				_ => ear.run(p.iter().map(|p| p.extend(0.0)), |t| out.push(t.map(|i| p[i as usize]))),
			}
		}
		out
	}
	/// Corners that lie at the same vertex and place: a selected one selects them all.
	pub fn twins(&self) -> Vec<u32> {
		let fans = Fans::new(&self.m);
		let mut id: Vec<u32> = (0..self.m.corners() as u32).collect();
		for v in 0..self.m.verts() {
			let l = fans.of(v);
			for (i, &c) in l.iter().enumerate() {
				if let Some(&d) = l[..i].iter().find(|&&d| (self.uv[d as usize] - self.uv[c as usize]).abs().max_element() <= 1e-6 * (1.0 + self.uv[c as usize].abs().max_element())) {
					id[c as usize] = id[d as usize];
				}
			}
		}
		id
	}
	pub fn move_island(&mut self, s: &Split, k: usize, f: impl Fn(Vec2) -> Vec2) {
		for i in 0..s.faces[k].len() {
			for c in self.m.face_range(s.faces[k][i] as usize) {
				self.uv[c] = f(self.uv[c]);
			}
		}
		self.changed = true;
	}
	fn store(self, s: &mut Session) {
		let id = s.doc.objects.get(self.object).unwrap().data_id::<Mesh>().unwrap();
		let m = s.doc.meshes.get_mut(id).unwrap();
		if self.changed {
			m.set_attr(&self.name, Domain::Corner, AttrData::Vec2(self.uv.into()));
			if m.vec2s(&m.active_uv).is_none() {
				m.active_uv = self.name;
			}
		}
		if self.picked && self.synced {
			let t = s.doc.active_scene().tools.clone();
			let m = s.doc.meshes.get_mut(id).unwrap();
			let (mut v, mut e, mut f) = (vec![0u8; m.verts()], vec![0u8; m.edges.len()], vec![0u8; m.faces()]);
			let of = |v: &[u8], m: &Mesh| -> Vec<u8> { m.edges.iter().map(|e| v[e[0] as usize] & v[e[1] as usize]).collect() };
			(0..f.len()).for_each(|i| f[i] = (self.on[i] && self.m.face_range(i).all(|c| self.sel[c])) as u8);
			if t.select_vert {
				(0..self.sel.len()).filter(|&c| self.sel[c]).for_each(|c| v[m.corner_verts[c] as usize] = 1);
				e = of(&v, m);
			} else if t.select_edge {
				(0..self.sel.len()).filter(|&c| self.sel[c] && self.sel[chart::next(m, self.cf[c], c)]).for_each(|c| e[m.corner_edges[c] as usize] = 1);
			} else {
				(0..self.sel.len()).filter(|&c| f[self.cf[c] as usize] != 0).for_each(|c| e[m.corner_edges[c] as usize] = 1);
			}
			if !t.select_vert {
				m.edges.iter().zip(&e).filter(|x| *x.1 != 0).for_each(|(e, _)| e.iter().for_each(|x| v[*x as usize] = 1));
			}
			m.set_attr(attr::SEL_VERT, Domain::Vertex, AttrData::Bool(v.into()));
			m.set_attr(attr::SEL_EDGE, Domain::Edge, AttrData::Bool(e.into()));
			m.set_attr(attr::SEL_FACE, Domain::Face, AttrData::Bool(f.into()));
		} else if self.picked {
			let m = s.doc.meshes.get_mut(id).unwrap();
			if self.sel.iter().enumerate().all(|(c, s)| *s == self.on[self.cf[c] as usize]) {
				m.attrs.remove(attr::SEL_UV);
			} else {
				m.set_attr(attr::SEL_UV, Domain::Corner, AttrData::Bool(self.sel.iter().map(|x| *x as u8).collect()));
			}
		}
	}
}

/// The meshes a command works on whose part is the coordinates, not the surface: with the selection of the mesh where
/// the two go together.
pub fn gather_uv(s: &Session, objects: &[String]) -> Result<Vec<Work>> {
	if s.mode == Mode::Edit && objects.is_empty() && synced(s) { Ok(vec![Work::with_mesh(s, s.active_mesh()?.0)?]) } else { gather(s, objects) }
}
/// The meshes a command works on.
pub fn gather(s: &Session, objects: &[String]) -> Result<Vec<Work>> {
	if s.mode == Mode::Edit && objects.is_empty() {
		return Ok(vec![Work::new(s, s.active_mesh()?.0, false)?]);
	}
	let mut seen = Vec::new();
	let mut out = Vec::new();
	for o in s.targets(objects)? {
		let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>();
		if id.is_some() && !seen.contains(&id) && s.doc.meshes.get(id.unwrap()).unwrap().faces() > 0 {
			seen.push(id);
			out.push(Work::new(s, o, true)?);
		}
	}
	if out.is_empty() { Err(anyhow!("no mesh with faces is selected")) } else { Ok(out) }
}
/// Run a change on every mesh; the reports are put together.
pub fn each(s: &mut Session, objects: &[String], f: impl FnMut(&mut Work) -> Result<Json>) -> Result<Json> {
	let l = gather(s, objects)?;
	over(s, l, f)
}
pub fn each_uv(s: &mut Session, objects: &[String], f: impl FnMut(&mut Work) -> Result<Json>) -> Result<Json> {
	let l = gather_uv(s, objects)?;
	over(s, l, f)
}
fn over(s: &mut Session, mut l: Vec<Work>, mut f: impl FnMut(&mut Work) -> Result<Json>) -> Result<Json> {
	let mut out = Vec::new();
	for w in &mut l {
		let mut j = f(w)?;
		if let Json::Object(o) = &mut j {
			o.insert("name".into(), json!(s.doc.objects.get(w.object).unwrap().name));
		}
		out.push(j);
	}
	l.into_iter().for_each(|w| w.store(s));
	Ok(if out.len() == 1 { out.pop().unwrap() } else { json!({ "objects": out }) })
}

#[derive(Clone, Debug)]
pub struct Unwrap {
	pub method: Method,
	pub steps: u32,
	/// cut closed pieces and handles where no seam does
	pub cut: bool,
	/// leave islands without pins as they are
	pub pinned: bool,
}
impl Default for Unwrap {
	fn default() -> Self {
		Unwrap { method: Method::default(), steps: 10, cut: true, pinned: false }
	}
}
pub struct Unwrapped {
	/// islands that were laid out anew, by a face of each
	pub islands: usize,
	/// edges that had to be cut
	pub cuts: Vec<u32>,
	/// triangles that lie face down
	pub flipped: usize,
	/// islands held by pins, by their first face
	pub fixed: Vec<u32>,
	/// what belongs together
	pub split: Split,
}
/// Lay the chosen faces flat along the seams. Islands with pins stay where their pins are.
pub fn unwrap(w: &mut Work, o: &Unwrap) -> Result<Unwrapped> {
	let seam: Vec<bool> = w.m.bools(attr::SEAM).map_or_else(|| vec![false; w.m.edges.len()], |s| s.iter().map(|x| *x != 0).collect());
	let mut seam = seam;
	let on = |f: usize| w.on[f];
	let mut s = Split::new(&w.m, &w.cf, &w.sides, &on, &|e, _| !seam[e]);
	let mut cuts = Vec::new();
	if o.cut {
		// one round is not always enough: a slit may leave a piece that is nearly closed
		for _ in 0..3 {
			let more: Vec<u32> = (0..s.faces.len()).into_par_iter().flat_map_iter(|k| if cut::shape(&w.m, &s, k).needs_cut() { cut::cut(&w.m, &s, k) } else { Vec::new() }).collect();
			if more.is_empty() {
				break;
			}
			more.iter().for_each(|&e| seam[e as usize] = true);
			cuts.extend(more);
			s = Split::new(&w.m, &w.cf, &w.sides, &on, &|e, _| !seam[e]);
		}
	}
	type Laid = Option<(Vec<DVec2>, usize, bool)>;
	let mut done: Vec<Option<Laid>> = (0..s.faces.len()).map(|_| None).collect();
	if o.pinned {
		(0..done.len()).filter(|&k| !w.corners(&s, k).any(|i| w.pin[i])).for_each(|k| done[k] = Some(None));
	}
	for round in 0..12 {
		let fresh: Vec<(usize, Laid, Vec<u32>)> = (0..s.faces.len())
			.into_par_iter()
			.filter(|&k| done[k].is_none())
			.map(|k| {
				let c = Chart::new(&w.m, &s, k, &mut r3d_core::EarClip::default());
				let mut pins = vec![None; c.n];
				w.corners(&s, k).filter(|&i| w.pin[i]).for_each(|i| pins[s.local[i] as usize] = Some(w.uv[i].as_dvec2()));
				let held = pins.iter().any(|p| p.is_some());
				let Some(x) = flatten::flatten(&c, o.method, o.steps, &pins) else { return (k, None, Vec::new()) };
				let mut extra = Vec::new();
				if o.cut && !held && round < 11 {
					// what lies over itself is parted between the two faces that are farthest from each other
					let flat: Vec<[Vec2; 3]> = c.tris.iter().map(|t| t.map(|v| x[v as usize].as_vec2())).collect();
					let mid = |t: u32| c.tris[t as usize].iter().map(|&v| c.p[v as usize]).sum::<glam::DVec3>();
					let far = stats::clashes(&flat).into_iter().filter(|p| c.face[p.0 as usize] != c.face[p.1 as usize]).max_by(|p, q| mid(p.0).distance_squared(mid(p.1)).total_cmp(&mid(q.0).distance_squared(mid(q.1))));
					if let Some((a, b)) = far {
						extra = cut::halve(&w.m, &s, &w.sides, &w.cf, c.face[a as usize], c.face[b as usize]);
					}
				}
				let f = flatten::flipped(&c, &x);
				(k, Some((x, f, held)), extra)
			})
			.collect();
		let mut more = Vec::new();
		let mut again = vec![false; s.faces.len()];
		for (k, x, e) in fresh {
			done[k] = Some(x);
			if !e.is_empty() {
				again[k] = true;
				more.extend(e);
			}
		}
		if more.is_empty() {
			break;
		}
		more.iter().for_each(|&e| seam[e as usize] = true);
		cuts.extend(more);
		let old: rustc_hash::FxHashMap<u32, usize> = s.faces.iter().enumerate().filter(|x| !again[x.0]).map(|(k, f)| (f[0], k)).collect();
		s = Split::new(&w.m, &w.cf, &w.sides, &on, &|e, _| !seam[e]);
		done = s.faces.iter().map(|f| old.get(&f[0]).and_then(|&k| done[k].take())).collect();
	}
	let done: Vec<Laid> = done.into_iter().map(|d| d.flatten()).collect();
	let mut flipped = 0;
	let mut fixed = Vec::new();
	for (k, d) in done.iter().enumerate() {
		let Some((x, f, held)) = d else { continue };
		flipped += f;
		if *held {
			fixed.push(s.faces[k][0]);
		}
		for &f in &s.faces[k] {
			for c in w.m.face_range(f as usize) {
				w.uv[c] = x[s.local[c] as usize].as_vec2();
			}
		}
	}
	w.changed = true;
	Ok(Unwrapped { islands: s.faces.len(), cuts, flipped, fixed, split: s })
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Target {
	/// the square from 0 to 1
	#[default]
	Unit,
	/// the tile the selection lies in
	Closest,
	/// the space it takes now
	Bounds,
}
#[derive(Clone, Debug, Default)]
pub struct Packing {
	pub o: pack::Options,
	pub target: Target,
	pub tile: [i32; 2],
	pub merge: bool,
	/// width by height of the texture
	pub aspect: f32,
}
/// Pack islands of several meshes into one square. `list`: mesh and island. Returns the scale they got.
pub fn pack_islands(ws: &mut [&mut Work], splits: &[Split], list: &[(usize, usize)], p: &Packing) -> f32 {
	if list.is_empty() {
		return 1.0;
	}
	let a = if p.aspect > 0.0 { p.aspect } else { 1.0 };
	// textures that are not square: work in units that are
	let stretch = Vec2::new(a, 1.0);
	let tris: Vec<Vec<[Vec2; 3]>> = list.iter().map(|&(w, k)| ws[w].tris(&splits[w], k).into_iter().map(|t| t.map(|p| p * stretch)).collect()).collect();
	let mut group: Vec<Vec<usize>> = (0..list.len()).map(|i| vec![i]).collect();
	if p.merge {
		group = stats::overlapping(&tris);
	}
	let (lo, hi) = tris.iter().flatten().flatten().fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let shapes: Vec<Vec<[Vec2; 3]>> = group.iter().map(|g| g.iter().flat_map(|&i| tris[i].iter().copied()).collect()).collect();
	let places = pack::pack(&shapes, &pack::Options { wide: if p.target == Target::Bounds { 1.0 } else { a }, ..p.o.clone() });
	let (at, size) = match p.target {
		Target::Unit => (Vec2::new(p.tile[0] as f32, p.tile[1] as f32) * stretch, 1.0),
		Target::Closest => (((lo + hi) * 0.5 / stretch).floor() * stretch, 1.0),
		Target::Bounds => (lo, (hi - lo).max_element().max(1e-12)),
	};
	for (g, q) in group.iter().zip(&places) {
		for &i in g {
			let (w, k) = list[i];
			ws[w].move_island(&splits[w], k, |uv| (q.apply(uv * stretch) * if p.o.scale { size } else { 1.0 } + at) / stretch);
		}
	}
	places[0].scale * size
}
/// Give islands the same size of texture per area of surface. `keep`: total area in the map stays.
pub fn even_scale(w: &mut Work, s: &Split, list: &[usize]) {
	let sizes: Vec<(f64, f64)> = list
		.iter()
		.map(|&k| {
			let a2: f64 = w.tris(s, k).iter().map(|t| ((t[1] - t[0]).perp_dot(t[2] - t[0]) as f64 * 0.5).abs()).sum();
			let a3: f64 = s.faces[k].iter().map(|&f| r3d_core::newell(w.m.face_verts(f as usize).iter().map(|&v| w.m.positions[v as usize])).length() as f64 * 0.5).sum();
			(a2, a3)
		})
		.collect();
	let (t2, t3) = sizes.iter().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
	if t2 <= 0.0 || t3 <= 0.0 {
		return;
	}
	for (&k, (a2, a3)) in list.iter().zip(&sizes) {
		if *a2 <= 1e-20 {
			continue;
		}
		let f = ((a3 / a2) * (t2 / t3)).sqrt() as f32;
		let (lo, hi) = w.corners(s, k).map(|c| w.uv[c]).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
		let mid = (lo + hi) * 0.5;
		w.move_island(s, k, |p| mid + (p - mid) * f);
	}
}

params! {
	struct UnwrapArgs {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// minimum_stretch (sizes and angles as true as possible, no folds), angle_based or conformal (angles only)
		method: Method,
		/// Rounds of minimum_stretch
		iterations: u32 = 10,
		/// Cut where seams are missing: closed pieces, handles, and pieces that would come to lie over themselves
		auto_cut: bool = true,
		/// Mark the edges that had to be cut as seams
		mark_seams: bool = true,
		/// Only islands held by pins; all others stay as they are
		only_pinned: bool,
		/// Pack the islands into the square; off = they lie one over another in the size of the surface
		pack: bool = true,
		/// Gap between islands, as a share of the square
		margin: f32 = 0.003,
		/// Width by height of the texture
		aspect: f32 = 1.0,
	}
	struct PackArgs {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		/// none, cardinal (quarter turns) or any (straightened, then quarter turns)
		rotate: Turn,
		/// Make the islands as large as possible
		scale: bool = true,
		/// Gap between islands, as a share of the square
		margin: f32 = 0.003,
		/// Treat islands as boxes
		boxes: bool,
		/// Give all islands the same texel density first
		average_scale: bool,
		/// Islands that lie over each other stay so
		merge_overlap: bool,
		/// unit, closest (the UDIM tile they lie in) or bounds (the room they take now)
		target: Target,
		/// UDIM tile for `unit`: column and row; 0, 0 is 1001
		tile: [i32; 2],
		/// Several objects share one square; off = every object gets its own
		together: bool = true,
		/// Leave islands with pins where they are
		keep_pinned: bool = true,
		/// Cells along a side while packing, 0 = by the number of islands. More packs tighter and takes longer.
		precision: usize,
		/// Width by height of the texture
		aspect: f32 = 1.0,
	}
	struct Objects {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
	}
	struct Stretch {
		/// Objects; empty = the selected faces in edit mode, else the selected objects
		objects: Vec<String>,
		iterations: u32 = 20,
		/// Share of the old coordinates that is mixed in again
		blend: f32,
	}
	struct AddMap {
		/// Objects; empty = the active object
		objects: Vec<String>,
		name: String,
		/// Start with the coordinates of the active map
		copy: bool = true,
	}
	struct MapName {
		/// Objects; empty = the active object
		objects: Vec<String>,
		/// Name of the map; empty = the active one
		name: String,
		/// New name, for map_rename
		new_name: String,
	}
}

fn do_unwrap(s: &mut Session, a: UnwrapArgs) -> Result<Json> {
	let mut seams = Vec::new();
	let r = each(s, &a.objects, |w| {
		let r = unwrap(w, &Unwrap { method: a.method, steps: a.iterations.min(500), cut: a.auto_cut, pinned: a.only_pinned })?;
		let list: Vec<(usize, usize)> = (0..r.split.faces.len()).filter(|k| !r.fixed.contains(&r.split.faces[*k][0])).map(|k| (0, k)).collect();
		if a.pack && !a.only_pinned {
			let p = Packing { o: pack::Options { margin: a.margin, ..Default::default() }, aspect: a.aspect, ..Default::default() };
			pack_islands(&mut [w], std::slice::from_ref(&r.split), &list, &p);
		}
		seams.push((w.object, r.cuts.clone()));
		Ok(json!({ "islands": r.islands, "cut_edges": r.cuts.len(), "flipped": r.flipped }))
	})?;
	if a.mark_seams {
		for (o, l) in seams.into_iter().filter(|x| !x.1.is_empty()) {
			let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap();
			let m = s.doc.meshes.get_mut(id).unwrap();
			let mut v = m.bools(attr::SEAM).map_or_else(|| vec![0; m.edges.len()], |b| b.to_vec());
			l.iter().for_each(|&e| v[e as usize] = 1);
			m.set_attr(attr::SEAM, Domain::Edge, AttrData::Bool(v.into()));
		}
	}
	Ok(r)
}
fn do_pack(s: &mut Session, a: PackArgs) -> Result<Json> {
	let mut l = gather_uv(s, &a.objects)?;
	let p = Packing { o: pack::Options { turn: a.rotate, scale: a.scale, margin: a.margin.clamp(0.0, 0.25), boxes: a.boxes, cells: a.precision.min(8192), wide: 1.0 }, target: a.target, tile: a.tile, merge: a.merge_overlap, aspect: a.aspect };
	let splits: Vec<Split> = l.iter().map(|w| w.islands()).collect();
	let mut lists = Vec::new();
	for (i, (w, s)) in l.iter_mut().zip(&splits).enumerate() {
		let k: Vec<usize> = w.chosen(s)?.into_iter().filter(|&k| !(a.keep_pinned && w.corners(s, k).any(|c| w.pin[c]))).collect();
		if a.average_scale {
			even_scale(w, s, &k);
		}
		lists.push(k.into_iter().map(|k| (i, k)).collect::<Vec<_>>());
	}
	let n: usize = lists.iter().map(|l| l.len()).sum();
	if n == 0 {
		bail!("all islands are pinned");
	}
	let mut scale = Vec::new();
	{
		let mut refs: Vec<&mut Work> = l.iter_mut().collect();
		if a.together {
			scale.push(pack_islands(&mut refs, &splits, &lists.concat(), &p));
		} else {
			lists.iter().for_each(|k| scale.push(pack_islands(&mut refs, &splits, k, &p)));
		}
	}
	let used: f32 = l.iter().zip(&splits).flat_map(|(w, s)| (0..s.faces.len()).flat_map(|k| w.tris(s, k)).collect::<Vec<_>>()).map(|t| ((t[1] - t[0]).perp_dot(t[2] - t[0]) * 0.5).abs()).sum();
	l.into_iter().for_each(|w| w.store(s));
	Ok(json!({ "islands": n, "scale": scale[0], "coverage": used / scale.len() as f32 }))
}
fn least_stretch(w: &mut Work, a: &Stretch) -> Result<Json> {
	let s = w.islands();
	let list = w.chosen(&s)?;
	let done: Vec<(usize, Vec<DVec2>, f64)> = list
		.par_iter()
		.map(|&k| {
			let c = Chart::new(&w.m, &s, k, &mut r3d_core::EarClip::default());
			let at = s.corners(&w.m, k);
			let old: Vec<DVec2> = at.iter().map(|&c| w.uv[c as usize].as_dvec2()).collect();
			let held: Vec<bool> = at.iter().map(|&c| w.pin[c as usize]).collect();
			let pinned = held.iter().filter(|h| **h).count();
			let mut x = old.clone();
			let area: f64 = c.tris.iter().map(|t| chart::area2(&x, t)).sum();
			// islands that lie on their back are turned over for the work
			let back = area < 0.0;
			if back {
				x.iter_mut().for_each(|p| p.x = -p.x);
			}
			let e;
			if flatten::flipped(&c, &x) > 0 {
				let pins: Vec<Option<DVec2>> = held.iter().zip(&x).map(|(h, x)| h.then_some(*x)).collect();
				let Some(y) = flatten::flatten(&c, Method::MinimumStretch, a.iterations, &pins) else { return (k, old, f64::INFINITY) };
				x = y;
				e = 0.0;
			} else {
				// the shapes in the scale of the map
				let f = (area.abs() / c.total()).sqrt().max(1e-12);
				let d = Chart { flat: c.flat.iter().map(|q| q.map(|v| v * f)).collect(), area: c.area.iter().map(|q| q * f * f).collect(), n: c.n, tris: c.tris.clone(), p: Vec::new(), face: Vec::new() };
				e = flatten::slim(&d, &mut x, &held, a.iterations.min(1000));
			}
			if back {
				x.iter_mut().for_each(|p| p.x = -p.x);
			}
			if pinned < 2 {
				fit(&mut x, &old, !matches!(pinned, 1));
			}
			let b = a.blend.clamp(0.0, 1.0) as f64;
			x.iter_mut().zip(&old).for_each(|(x, o)| *x = x.lerp(*o, b));
			(k, x, e)
		})
		.collect();
	for (k, x, _) in &done {
		for &f in &s.faces[*k] {
			for c in w.m.face_range(f as usize) {
				w.uv[c] = x[s.local[c] as usize].as_vec2();
			}
		}
	}
	w.changed = true;
	Ok(json!({ "islands": done.len() }))
}
/// Move, turn and scale `x` so that it lies on `to` as well as it can. `free`: also the size.
fn fit(x: &mut [DVec2], to: &[DVec2], free: bool) {
	let n = x.len().max(1) as f64;
	let (a, b) = (x.iter().sum::<DVec2>() / n, to.iter().sum::<DVec2>() / n);
	let z = x.iter().zip(to).fold(DVec2::ZERO, |s, (p, q)| {
		let (p, q) = (*p - a, *q - b);
		s + DVec2::new(p.dot(q), p.perp_dot(q))
	});
	let d: f64 = x.iter().map(|p| (*p - a).length_squared()).sum();
	let r = if d <= 0.0 || z.length() <= 0.0 { DVec2::X } else if free { z / d } else { z.normalize() };
	x.iter_mut().for_each(|p| *p = b + r.rotate(*p - a));
}

fn maps(s: &mut Session, objects: &[String], mut f: impl FnMut(&mut Mesh) -> Result<Json>) -> Result<Json> {
	let l = if objects.is_empty() { vec![s.active()?] } else { s.targets(objects)? };
	let mut out = Json::Null;
	for o in l {
		let ob = s.doc.objects.get(o).unwrap();
		let id = ob.data_id::<Mesh>().ok_or_else(|| anyhow!("{} is not a mesh", ob.name))?;
		out = f(s.doc.meshes.get_mut(id).unwrap())?;
	}
	Ok(out)
}

pub fn register(r: &mut Registry) {
	r.add::<UnwrapArgs, _, _>("uv.unwrap", "Unwrap", "Lay the surface flat along the seams and pack the pieces. Pinned coordinates stay.", do_unwrap).keys(&["edit:U"]).menu("UV");
	r.add::<PackArgs, _, _>("uv.pack_islands", "Pack Islands", "Arrange the islands so that they fill the square without overlap.", do_pack).keys(&["uv:Ctrl+P"]).menu("UV");
	r.add::<Objects, _, _>("uv.average_islands_scale", "Average Islands Scale", "Give every island the same size of texture per area of surface.", |s, a| {
		each_uv(s, &a.objects, |w| {
			let i = w.islands();
			let l = w.chosen(&i)?;
			even_scale(w, &i, &l);
			Ok(json!({ "islands": l.len() }))
		})
	})
	.keys(&["uv:Ctrl+A"])
	.menu("UV");
	r.add::<Stretch, _, _>("uv.minimize_stretch", "Minimize Stretch", "Relax the islands so that sizes and angles come nearer to the surface. Pinned coordinates stay.", |s, a| each_uv(s, &a.objects.clone(), |w| least_stretch(w, &a))).keys(&["uv:Ctrl+V"]).wheel("iterations").menu("UV");
	r.add::<AddMap, _, _>("uv.map_add", "Add UV Map", "Add a UV map and use it.", |s, a| {
		maps(s, &a.objects, |m| {
			let old = m.vec2s(&m.active_uv).cloned().or_else(|| m.uvs().cloned());
			let base = if a.name.is_empty() { attr::UV } else { &a.name };
			let name = (0..).map(|i| if i == 0 { base.to_string() } else { format!("{base}.{i:03}") }).find(|n| !m.attrs.contains_key(n)).unwrap();
			let v = old.filter(|_| a.copy).unwrap_or_else(|| {
				// every face over the whole square
				(0..m.faces()).flat_map(|f| { let n = m.face_range(f).len(); (0..n).map(move |i| if n == 4 { [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y][i] } else { Vec2::from_angle((i as f32 / n as f32 - 0.25) * std::f32::consts::TAU) * 0.5 + 0.5 }) }).collect()
			});
			m.set_attr(&name, Domain::Corner, AttrData::Vec2(v));
			m.active_uv = name.clone();
			Ok(json!({ "name": name, "maps": m.uv_names() }))
		})
	})
	.menu("UV/Maps");
	r.add::<MapName, _, _>("uv.map_remove", "Remove UV Map", "Delete a UV map.", |s, a| {
		maps(s, &a.objects, |m| {
			let n = if a.name.is_empty() { m.active_uv.clone() } else { a.name.clone() };
			if m.vec2s(&n).is_none() {
				bail!("no UV map '{n}'");
			}
			m.attrs.remove(&n);
			if m.active_uv == n {
				m.active_uv = m.uv_names().into_iter().next().unwrap_or_else(|| attr::UV.into());
			}
			Ok(json!({ "maps": m.uv_names(), "active": m.active_uv }))
		})
	})
	.menu("UV/Maps");
	r.add::<MapName, _, _>("uv.map_rename", "Rename UV Map", "Rename a UV map.", |s, a| {
		maps(s, &a.objects, |m| {
			let n = if a.name.is_empty() { m.active_uv.clone() } else { a.name.clone() };
			if a.new_name.is_empty() || m.attrs.contains_key(&a.new_name) {
				bail!("give a new name that is not in use");
			}
			if m.vec2s(&n).is_none() {
				bail!("no UV map '{n}'");
			}
			let v = m.attrs.remove(&n).unwrap();
			m.attrs.insert(a.new_name.clone(), v);
			if m.active_uv == n {
				m.active_uv = a.new_name.clone();
			}
			Ok(json!({ "maps": m.uv_names(), "active": m.active_uv }))
		})
	})
	.menu("UV/Maps");
	r.add::<MapName, _, _>("uv.map_set_active", "Use UV Map", "Choose the UV map that is shown and edited.", |s, a| {
		maps(s, &a.objects, |m| {
			if m.vec2s(&a.name).is_none() {
				bail!("no UV map '{}'; there are {:?}", a.name, m.uv_names());
			}
			m.active_uv = a.name.clone();
			Ok(json!({ "active": m.active_uv }))
		})
	})
	.menu("UV/Maps");
	project::register(r);
	edit::register(r);
	stats::register(r);
}

#[cfg(test)]
mod tests {
	use crate::{prim, testing::*};
	use r3d_core::attr;
	use serde_json::{Value as Json, json};
	fn f(j: &Json, k: &str) -> f64 {
		j[k].as_f64().unwrap()
	}
	#[test]
	fn shapes_that_can_be_flat_are() {
		// cube: cut by itself along its edges, no stretch at all
		for method in ["minimum_stretch", "angle_based", "conformal"] {
			let mut s = session(&prim::cube(2.0));
			let r = run(&mut s, "uv.unwrap", json!({ "method": method }));
			let q = run(&mut s, "uv.stats", json!({}));
			assert!(r["islands"] == 1 && f(&q, "stretch") < 1.0001 && f(&q, "overlap") == 0.0 && r["flipped"] == 0, "{method} {r} {q}");
			// a cylinder with one seam and its caps cut off
			let mut s = session(&prim::cone(1.0, 1.0, 2.0, 32, true));
			run(&mut s, "uv.auto_seams", json!({}));
			let r = run(&mut s, "uv.unwrap", json!({ "method": method, "auto_cut": false }));
			assert_eq!(r["islands"], 3);
			let mut s = session(&prim::cone(1.0, 1.0, 2.0, 32, false));
			let m = mesh(&s);
			let e = (0..m.edges.len()).find(|&e| m.edges[e][0].abs_diff(m.edges[e][1]) == 32).unwrap();
			run(&mut s, "mesh.select_mode", json!({ "mode": "edge" }));
			run(&mut s, "mesh.select", json!({ "edges": [e] }));
			run(&mut s, "mesh.mark_seam", json!({}));
			run(&mut s, "mesh.select_all", json!({}));
			run(&mut s, "uv.unwrap", json!({ "method": method }));
			let q = run(&mut s, "uv.stats", json!({}));
			assert!(f(&q, "stretch") < 1.001 && f(&q, "overlap") == 0.0, "{method} {q}");
		}
	}
	#[test]
	fn curved_shapes_stretch_little() {
		for (m, most) in [
			(crate::subdiv::catmull_clark(&prim::cube(2.0), 3, &Default::default()), 1.35),
			(prim::torus(1.0, 0.4, 32, 16), 1.25),
			(noisy(prim::ico_sphere(1.0, 4), 0.02, 3), 1.5),
			(prim::uv_sphere(1.0, 24, 12), 1.5),
		] {
			let mut s = session(&m);
			let r = run(&mut s, "uv.unwrap", json!({ "iterations": 30 }));
			let q = run(&mut s, "uv.stats", json!({}));
			println!("{} {r} {q}", m.name);
			assert!(r["flipped"] == 0 && f(&q, "stretch") < most, "{} {r} {q}", m.name);
			// angle based and conformal ones keep the angles better
			let a = f(&q, "angle_distortion");
			run(&mut s, "uv.unwrap", json!({ "method": "angle_based" }));
			let q = run(&mut s, "uv.stats", json!({}));
			println!("  by angles {q}");
			assert!(f(&q, "angle_distortion") < a + 0.02, "{} {q} {a}", m.name);
		}
	}
	#[test]
	fn pins_hold() {
		let mut s = session(&prim::grid(2.0, 8, 8));
		run(&mut s, "uv.select", json!({ "verts": [0, 8] }));
		run(&mut s, "uv.pin", json!({}));
		for method in ["minimum_stretch", "angle_based", "conformal"] {
			run(&mut s, "uv.unwrap", json!({ "method": method }));
			let m = mesh(&s);
			for c in 0..m.corners() {
				let p = m.positions[m.corner_verts[c] as usize].truncate() * 0.5 + 0.5;
				assert!(m.uvs().unwrap()[c].distance(p) < 1e-3, "{method} {p} {}", m.uvs().unwrap()[c]);
			}
		}
	}
	#[test]
	fn every_command_on_everything() {
		for m in zoo() {
			for (id, p) in [
				("uv.unwrap", json!({})),
				("uv.unwrap", json!({ "method": "angle_based" })),
				("uv.unwrap", json!({ "method": "conformal", "auto_cut": false })),
				("uv.smart_project", json!({})),
				("uv.cube_project", json!({ "scale_to_bounds": true })),
				("uv.cylinder_project", json!({})),
				("uv.sphere_project", json!({ "axis": "x" })),
				("uv.project_from_view", json!({ "view": "front" })),
				("uv.lightmap_pack", json!({})),
				("uv.follow_active_quads", json!({})),
				("uv.minimize_stretch", json!({})),
				("uv.average_islands_scale", json!({})),
				("uv.pack_islands", json!({ "average_scale": true })),
				("uv.pack_islands", json!({ "merge_overlap": true, "aspect": 2.0 })),
				("uv.auto_seams", json!({ "clear": true })),
				("uv.seams_from_islands", json!({})),
				("uv.stitch", json!({})),
				("uv.align", json!({ "islands": true })),
				("uv.merge_by_distance", json!({ "threshold": 0.05 })),
				("uv.texel_density", json!({})),
				("uv.reset", json!({})),
				("uv.map_add", json!({})),
				("uv.stats", json!({})),
			] {
				for ratio in [0.6, 1.0] {
					let mut s = session(&m);
					if ratio < 1.0 {
						run(&mut s, "mesh.select_mode", json!({ "mode": "face" }));
						run(&mut s, "mesh.select_none", json!({}));
						run(&mut s, "mesh.select_random", json!({ "ratio": ratio }));
					}
					try_run(&mut s, id, p.clone());
					assert!(mesh(&s).uvs().is_none_or(|u| u.iter().all(|p| p.is_finite())), "{id} {p} on {}", m.name);
				}
			}
			if m.faces() == 0 {
				continue;
			}
			// after these there is no overlap
			for id in ["uv.unwrap", "uv.smart_project", "uv.lightmap_pack"] {
				let mut s = session(&m);
				s.run("mesh.recalc_normals", json!({})).unwrap();
				run(&mut s, id, json!({}));
				let q = run(&mut s, "uv.stats", json!({}));
				println!("{id} {}: stretch {:.3} overlap {:.3} coverage {:.3} islands {}", m.name, f(&q, "stretch"), f(&q, "overlap"), f(&q, "coverage"), q["islands"]);
				assert!(f(&q, "overlap") < 0.05 && q["triangles_outside"] == 0, "{id} {} {q}", m.name);
			}
		}
	}
	#[test]
	fn following_quads() {
		// a bent strip becomes a straight one
		let mut g = prim::grid(2.0, 6, 3);
		g.positions.make_mut().iter_mut().for_each(|p| p.z = p.x * p.x);
		let mut s = session(&g);
		run(&mut s, "uv.follow_active_quads", json!({ "face": 0, "mode": "even" }));
		let m = mesh(&s);
		let u = m.uvs().unwrap();
		assert!((0..m.faces()).all(|f| { let r = m.face_range(f); (u[r.start + 1] - u[r.start]).distance(u[1] - u[0]) < 1e-4 }));
		run(&mut s, "uv.lightmap_pack", json!({}));
		run(&mut s, "uv.follow_active_quads", json!({ "face": 0 }));
		assert!((run(&mut s, "uv.stats", json!({}))["stretch"].as_f64().unwrap() - 1.0).abs() < 0.03);
		assert!(m.vec2s(attr::UV).is_some());
	}
	#[test]
	fn one_square_for_two_objects() {
		let mut s = session(&prim::cube(2.0));
		s.mode = r3d_core::Mode::Object;
		run(&mut s, "object.add_mesh", json!({ "kind": "cylinder", "name": "Can" }));
		run(&mut s, "uv.smart_project", json!({ "objects": ["Thing", "Can"] }));
		run(&mut s, "uv.pack_islands", json!({ "objects": ["Thing", "Can"], "average_scale": true }));
		let l: Vec<f64> = ["Thing", "Can"].iter().map(|n| f(&s.run("uv.stats", json!({ "objects": [n] })).unwrap(), "coverage")).collect();
		assert!(l[0] + l[1] > 0.5 && l[0] + l[1] < 1.0, "{l:?}");
		run(&mut s, "uv.texel_density", json!({ "objects": ["Can"], "density": 100.0 }));
		let q = s.run("uv.stats", json!({ "objects": ["Can"] })).unwrap();
		assert!((f(&q, "texel_density") - 100.0).abs() < 0.5, "{q}");
	}
}
