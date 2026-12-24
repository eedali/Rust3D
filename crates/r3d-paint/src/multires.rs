//! Multiresolution: a coarse mesh and what was sculpted on finer versions of it. Every level is the smoothed level below
//! plus a displacement in the frame of that surface (a hierarchy as in Zorin, Schroeder & Sweldens 1997), so the coarse
//! mesh can be bent and all details go along.
use crate::sculpt::target;
use anyhow::{Context, Result, bail};
use glam::Vec3;
use parking_lot::Mutex;
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::{AttrData, Buf, Domain, Id, Mesh, Modifier, Multires, Object, PropMap, Registry, Session, Value, attr};
use r3d_geom::modifier::{self, on_mesh};
use r3d_geom::normals::vertex_normals;
use r3d_geom::subdiv::{Options, UvSmooth, catmull_clark};
use rayon::prelude::*;
use serde_json::{Value as Json, json};

pub const KIND: &str = "multires";
const MANY: usize = 8192;
/// Corners of the finest level that is still allowed.
const LIMIT: usize = 200_000_000;

/// The surface a level is displaced from.
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
	pub p: Vec3,
	n: Vec3,
	x: Vec3,
}
impl Frame {
	#[inline]
	pub fn local(&self, p: Vec3) -> Vec3 {
		let d = p - self.p;
		Vec3::new(d.dot(self.x), d.dot(self.n.cross(self.x)), d.dot(self.n))
	}
	#[inline]
	pub fn place(&self, d: Vec3) -> Vec3 {
		if d == Vec3::ZERO { self.p } else { self.p + self.x * d.x + self.n.cross(self.x) * d.y + self.n * d.z }
	}
}
pub fn frames(m: &Mesh) -> Vec<Frame> {
	let n = vertex_normals(m);
	// the first corner at every vertex gives the direction across
	let mut to = vec![u32::MAX; m.verts()];
	for f in 0..m.faces() {
		let r = m.face_range(f);
		for c in r.clone() {
			let v = &mut to[m.corner_verts[c] as usize];
			if *v == u32::MAX {
				*v = m.corner_verts[if c + 1 == r.end { r.start } else { c + 1 }];
			}
		}
	}
	(0..m.verts())
		.into_par_iter()
		.with_min_len(MANY)
		.map(|v| {
			let (p, n) = (m.positions[v], n[v].normalize_or(Vec3::Z));
			let d = if to[v] == u32::MAX { Vec3::X } else { m.positions[to[v] as usize] - p };
			Frame { p, n, x: (d - n * d.dot(n)).normalize_or(n.any_orthonormal_vector()) }
		})
		.collect()
}
/// Vertices, edges, faces and corners of a level.
fn counts(m: &Mesh, level: usize) -> [usize; 4] {
	(0..level).fold([m.verts(), m.edges.len(), m.faces(), m.corners()], |[v, e, f, c], _| [v + e + f, 2 * e + c, c, 4 * c])
}
/// How many levels fit the mesh: none after its topology changed.
pub fn usable(m: &Mesh) -> usize {
	m.multires.levels.iter().enumerate().take_while(|(i, l)| l.len() == counts(m, i + 1)[0]).count()
}
pub fn options(params: &PropMap) -> Options {
	let get = |n: &str| params.get(n).and_then(|v| v.as_str()).unwrap_or_default().to_string();
	Options {
		uv: match get("uv_smooth").as_str() {
			"none" => UvSmooth::None,
			"preserve_corners" => UvSmooth::PreserveCorners,
			"smooth_all" => UvSmooth::All,
			_ => UvSmooth::PreserveBoundaries,
		},
		creases: params.get("use_creases").and_then(|v| v.as_bool()).unwrap_or(true),
		keep_corners: get("boundary_smooth") == "preserve_corners",
		..Default::default()
	}
}
fn bare(cage: &Mesh) -> Mesh {
	let mut m = cage.clone();
	m.multires = Multires::default();
	m.shape_keys.clear();
	if cage.multires.mask.len() == m.verts() {
		m.set_attr(attr::MASK, Domain::Vertex, AttrData::F32(cage.multires.mask.clone()));
	}
	m
}
/// Level `n` before its displacement, and the frames for it.
pub fn smoothed(cage: &Mesh, n: usize, o: &Options) -> (Mesh, Vec<Frame>) {
	let below = displaced(cage, n - 1, o);
	let mut m = catmull_clark(&below, 1, o);
	if cage.multires.mask.len() == m.verts() {
		m.set_attr(attr::MASK, Domain::Vertex, AttrData::F32(cage.multires.mask.clone()));
	}
	let f = frames(&m);
	(m, f)
}
pub fn displace(f: &[Frame], d: &[Vec3]) -> Vec<Vec3> {
	f.par_iter().zip(d).with_min_len(MANY).map(|(f, d)| f.place(*d)).collect()
}
/// The mesh at a level.
pub fn displaced(cage: &Mesh, n: usize, o: &Options) -> Mesh {
	if n == 0 {
		return bare(cage);
	}
	let (mut m, f) = smoothed(cage, n, o);
	m.positions = displace(&f, &cage.multires.levels[n - 1]).into();
	m
}
/// Face of the coarse mesh every face of a level comes from.
pub fn origins(cage: &Mesh, n: usize) -> Vec<u32> {
	let mut top = r3d_geom::flat::corner_faces(cage);
	for _ in 1..n {
		top = top.iter().flat_map(|f| [*f; 4]).collect();
	}
	top
}
fn with_hidden(cage: &Mesh, n: usize, m: &mut Mesh) {
	if let Some(h) = cage.bools(attr::HIDE_FACE).filter(|h| n > 0 && h.iter().any(|x| *x != 0)) {
		m.set_attr(attr::HIDE_FACE, Domain::Face, AttrData::Bool(origins(cage, n).iter().map(|f| h[*f as usize]).collect()));
	}
}

/// What sculpt mode has at hand anyway: coarse positions, displacements up to the level, its mesh.
type Ready = (Buf<Vec3>, Vec<Buf<Vec3>>, Mesh);
static READY: Mutex<Vec<Ready>> = Mutex::new(Vec::new());
pub fn hand_over(cage: &Mesh, n: usize, m: &Mesh) {
	let mut l = READY.lock();
	l.retain(|r| r.1.len() != n || !r.0.same(&cage.positions));
	l.insert(0, (cage.positions.clone(), cage.multires.levels[..n].to_vec(), m.clone()));
	l.truncate(2);
}
/// The mesh at a level with everything a picture needs.
pub fn at_level(cage: &Mesh, n: usize, o: &Options) -> Mesh {
	if let Some(r) = READY.lock().iter().find(|r| n > 0 && r.1.len() == n && r.0.same(&cage.positions) && r.1.iter().zip(&cage.multires.levels).all(|(a, b)| a.same(b))) {
		return Mesh { name: cage.name.clone(), materials: cage.materials.clone(), ..r.2.clone() };
	}
	let mut m = displaced(cage, n, o);
	with_hidden(cage, n, &mut m);
	m
}

// ---- commands
/// The modifier of an object, and the level that is sculpted.
pub fn on(o: &Object) -> Option<(usize, usize)> {
	let i = o.modifiers.iter().position(|m| m.kind == KIND)?;
	Some((i, o.modifiers[i].params.get("sculpt_levels").and_then(|v| v.as_i64()).unwrap_or(0).max(0) as usize))
}
params! {
	#[derive(serde::Serialize)]
	pub struct Subdivide {
		/// Name of the object; empty = the active one
		object: String,
		/// Number of levels to add
		levels: usize = 1,
		/// smooth: rounds the shape; simple: only cuts the faces
		mode: String = "smooth".into(),
	}
	#[derive(serde::Serialize)]
	pub struct OnLevel {
		object: String,
		/// Level to work on; empty = the one that is sculpted
		level: Option<usize>,
	}
	#[derive(serde::Serialize)]
	pub struct Delete {
		object: String,
		/// higher: levels above; lower: levels below, whose shape becomes the new coarse mesh; all: every level
		which: String = "higher".into(),
		level: Option<usize>,
	}
	#[derive(serde::Serialize)]
	pub struct Reshape {
		object: String,
		/// Object with as many vertices as a level: that level takes its shape
		from: String,
	}
}
struct Found {
	object: Id<Object>,
	mesh: Id<Mesh>,
	cage: Mesh,
	opt: Options,
	level: usize,
	levels: usize,
	slot: usize,
}
fn find(s: &Session, object: &str) -> Result<Found> {
	let (o, id) = target(s, object)?;
	let ob = s.doc.objects.get(o).unwrap();
	let (slot, level) = on(ob).with_context(|| format!("'{}' has no multiresolution levels: use multires.subdivide", ob.name))?;
	let cage = s.doc.meshes.get(id).unwrap().clone();
	let levels = usable(&cage);
	Ok(Found { object: o, mesh: id, opt: options(&ob.modifiers[slot].params), level: level.min(levels), levels, cage, slot })
}
fn set_levels(s: &mut Session, f: &Found, n: usize) {
	let p = &mut s.doc.objects.get_mut(f.object).unwrap().modifiers[f.slot].params;
	for k in ["levels", "sculpt_levels", "render_levels"] {
		p.insert(k.into(), Value::from(n as i64));
	}
}
pub fn subdivide(s: &mut Session, a: Subdivide) -> Result<Json> {
	let (o, _) = target(s, &a.object)?;
	if on(s.doc.objects.get(o).unwrap()).is_none() {
		let d = defs::def(DefKind::Modifier, KIND).context("the multires modifier is missing")?;
		// before everything that deforms, so that the details go along
		s.doc.objects.get_mut(o).unwrap().modifiers.insert(0, Modifier { name: d.label.clone(), kind: KIND.into(), params: d.defaults(), ..Default::default() });
	}
	let name = s.doc.objects.get(o).unwrap().name.clone();
	let mut f = find(s, &name)?;
	if f.cage.faces() == 0 {
		bail!("the mesh has no faces");
	}
	f.cage.multires.levels.truncate(f.levels);
	for _ in 0..a.levels.clamp(1, 8) {
		let n = f.cage.multires.levels.len() + 1;
		let c = counts(&f.cage, n);
		if c[3] > LIMIT / 4 {
			bail!("{} million faces are too many", c[2] / 1_000_000);
		}
		let d = match a.mode.as_str() {
			"smooth" => vec![Vec3::ZERO; c[0]],
			"simple" => {
				let below = displaced(&f.cage, n - 1, &f.opt);
				let flat = catmull_clark(&below, 1, &Options { smooth: false, ..f.opt });
				let fr = smoothed(&f.cage, n, &f.opt).1;
				fr.par_iter().zip(&flat.positions[..]).with_min_len(MANY).map(|(f, p)| f.local(*p)).collect()
			}
			m => bail!("'{m}' is not one of smooth, simple"),
		};
		f.cage.multires.levels.push(d.into());
	}
	let n = f.cage.multires.levels.len();
	s.doc.meshes.get_mut(f.mesh).unwrap().multires.levels = f.cage.multires.levels.clone();
	set_levels(s, &f, n);
	Ok(json!({ "levels": n, "faces": counts(&f.cage, n)[2] }))
}
pub fn delete(s: &mut Session, a: Delete) -> Result<Json> {
	let f = find(s, &a.object)?;
	let k = a.level.unwrap_or(f.level).min(f.levels);
	let left = match a.which.as_str() {
		"higher" => {
			s.doc.meshes.get_mut(f.mesh).unwrap().multires.levels.truncate(k);
			k
		}
		"lower" => {
			let mut m = displaced(&f.cage, k, &f.opt);
			with_hidden(&f.cage, k, &mut m);
			m.multires.levels = f.cage.multires.levels[k..].to_vec();
			let n = m.multires.levels.len();
			*s.doc.meshes.get_mut(f.mesh).unwrap() = Mesh { name: f.cage.name.clone(), ..m };
			n
		}
		"all" => {
			s.doc.meshes.get_mut(f.mesh).unwrap().multires = Multires::default();
			s.doc.objects.get_mut(f.object).unwrap().modifiers.remove(f.slot);
			return Ok(json!({ "levels": 0 }));
		}
		w => bail!("'{w}' is not one of higher, lower, all"),
	};
	set_levels(s, &f, left);
	Ok(json!({ "levels": left }))
}
/// Displacements that give level `n` these positions while the levels below follow its shape.
fn fit(cage: &mut Mesh, n: usize, p: &[Vec3], o: &Options) {
	cage.positions = p[..cage.verts()].to_vec().into();
	for k in 1..=n {
		let (m, f) = smoothed(cage, k, o);
		cage.multires.levels[k - 1] = f.par_iter().zip(&p[..m.verts()]).with_min_len(MANY).map(|(f, p)| f.local(*p)).collect::<Vec<_>>().into();
	}
}
fn store(s: &mut Session, f: Found) {
	let m = s.doc.meshes.get_mut(f.mesh).unwrap();
	(m.positions, m.multires) = (f.cage.positions, f.cage.multires);
	m.attrs.remove(attr::NORMAL);
}
pub fn apply_base(s: &mut Session, a: OnLevel) -> Result<Json> {
	let mut f = find(s, &a.object)?;
	let k = a.level.unwrap_or(f.level).min(f.levels);
	if k == 0 {
		bail!("take a level above 0");
	}
	let p = displaced(&f.cage, k, &f.opt).positions;
	fit(&mut f.cage, k, &p, &f.opt);
	store(s, f);
	Ok(json!({ "level": k }))
}
pub fn reshape(s: &mut Session, a: Reshape) -> Result<Json> {
	let mut f = find(s, &a.object)?;
	let (_, id) = target(s, &a.from)?;
	let p = s.doc.meshes.get(id).unwrap().positions.clone();
	let k = (1..=f.levels).find(|k| counts(&f.cage, *k)[0] == p.len()).with_context(|| format!("'{}' has {} vertices; no level has as many", a.from, p.len()))?;
	fit(&mut f.cage, k, &p, &f.opt);
	store(s, f);
	Ok(json!({ "level": k }))
}

pub fn init() {
	modifier::register(
		Def::new(KIND, "Multiresolution", "generate")
			.desc("Shows what was sculpted on finer versions of the mesh. multires.subdivide adds a level")
			.props([
				PropDef::new("levels", 0).range(0.0, 11.0).label("Levels in the viewport"),
				PropDef::new("sculpt_levels", 0).range(0.0, 11.0).label("Level to sculpt"),
				PropDef::new("render_levels", 0).range(0.0, 11.0).label("Levels in the render"),
				PropDef::choice("uv_smooth", &["preserve_boundaries", "none", "preserve_corners", "smooth_all"]),
				PropDef::choice("boundary_smooth", &["all", "preserve_corners"]).desc("Whether open sheets keep their corners"),
				PropDef::new("use_creases", true),
			]),
		|c, g| {
			on_mesh(g, |m| {
				let n = (if c.render { c.i("render_levels") } else { c.i("levels") }).max(0) as usize;
				let has = usable(m);
				if has < m.multires.levels.len() {
					bail!("the faces of the mesh have changed since it was sculpted: its levels do not fit any more");
				}
				*m = at_level(m, n.min(has), &options(c.params));
				Ok(())
			})
		},
	);
}
pub fn register(r: &mut Registry) {
	r.add::<Subdivide, _, _>("multires.subdivide", "Subdivide Multiresolution", "Add finer levels for sculpting; the first one adds the multires modifier.", subdivide).menu("Sculpt/Multiresolution").poll(crate::sculpt::on_mesh);
	r.add::<Delete, _, _>("multires.delete", "Delete Levels", "Take away the levels above or below the one that is sculpted, or all.", delete).menu("Sculpt/Multiresolution").poll(crate::sculpt::on_mesh);
	r.add::<OnLevel, _, _>("multires.apply_base", "Apply to Coarse Mesh", "Move the coarse mesh to the shape that was sculpted; the finer levels keep theirs.", apply_base).menu("Sculpt/Multiresolution").poll(crate::sculpt::on_mesh);
	r.add::<Reshape, _, _>("multires.reshape", "Reshape", "Give a level the shape of another mesh with as many vertices.", reshape).menu("Sculpt/Multiresolution").poll(crate::sculpt::on_mesh);
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_geom::prim;
	fn far(a: &[Vec3], b: &[Vec3]) -> f32 {
		assert_eq!(a.len(), b.len());
		a.iter().zip(b).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max)
	}
	#[test]
	fn levels_carry_details() {
		let mut m = prim::cube(2.0);
		let o = Options::default();
		for n in 1..=3 {
			let k = counts(&m, n)[0];
			m.multires.levels.push(vec![Vec3::ZERO; k].into());
		}
		assert_eq!(usable(&m), 3);
		assert!(far(&displaced(&m, 3, &o).positions, &catmull_clark(&m, 3, &o).positions) < 1e-5);
		// a bump on level 2 is there on level 3
		m.multires.levels[1].make_mut()[60] = Vec3::new(0.0, 0.0, 0.3);
		let (a, b) = (displaced(&m, 2, &o), catmull_clark(&m, 2, &o));
		assert!((a.positions[60].distance(b.positions[60]) - 0.3).abs() < 1e-5 && far(&a.positions[..60], &b.positions[..60]) < 1e-6);
		let top = displaced(&m, 3, &o);
		assert!(far(&top.positions, &catmull_clark(&m, 3, &o).positions) > 0.15);
		// turning the coarse mesh turns the details
		let q = glam::Quat::from_rotation_y(0.7);
		let mut t = m.clone();
		t.positions.make_mut().iter_mut().for_each(|p| *p = q * *p);
		assert!(far(&displaced(&t, 3, &o).positions, &top.positions.iter().map(|p| q * *p).collect::<Vec<_>>()) < 1e-4);
		// the coarse mesh in the shape of the finest: nothing moves up there
		let mut f = m.clone();
		fit(&mut f, 3, &top.positions, &o);
		assert!(far(&displaced(&f, 3, &o).positions, &top.positions) < 1e-4);
		assert!(far(&f.positions, &m.positions) > 0.3);
		// origins
		assert_eq!(origins(&m, 2).len(), 96);
		assert_eq!(origins(&m, 2)[95], 5);
	}
}
