//! Vertex groups and weights, and binding meshes to armatures.
use super::{armature, mesh, need_mesh, v3};
use crate::bones::{Rig, rig_of};
use crate::grid::{Grid, grid_of};
use crate::weights::{self as wt, Falloff as Fade, Rod};
use crate::{bone_edit, names, skin, solve};
use anyhow::{Result, anyhow, bail};
use glam::Vec3;
use r3d_core::*;
use r3d_eval::World;
use r3d_paint::aim::{Aim, Dab, Usual};
use r3d_paint::shape::frame;
use r3d_paint::stroke::{Falloff, Method, Place, Texture, Way};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};
use std::sync::Arc;

params! {
	Bind {
		/// Mesh objects. Default: the selected ones
		meshes: Vec<String>,
		/// Armature object. Default: the active one, else the selected one
		armature: String,
		/// heat (automatic weights along the surface) | envelope | nearest (every vertex to one bone) | empty (groups without weights) | keep (use the groups that are there)
		method: String = "heat".into(),
		/// Work out only these bones anew
		bones: Vec<String>,
		/// Most bones that may move one vertex; 0 = any number. Many game engines want 4
		limit: usize = 8,
		/// Weights below this are dropped
		clean: f32 = 0.005,
		/// Rounds of smoothing afterwards
		smooth: usize,
		/// Joints keep their volume when they twist
		preserve_volume: bool,
		/// Make the armature the parent of the meshes
		parent: bool = true,
	}
	Group {
		/// Mesh object. Default: the active one
		object: String,
		/// Name of the group
		group: String = "Group".into(),
		/// Weight for the selected vertices, or for `vertices`
		weight: Option<f32>,
		/// Vertices by number
		vertices: Vec<u32>,
	}
	RemoveGroups {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: the active one
		groups: Vec<String>,
		/// All groups that have no weight anywhere
		unused: bool,
	}
	RenameGroup {
		/// Mesh object. Default: the active one
		object: String,
		/// Group. Default: the active one
		group: String,
		/// New name
		name: String,
	}
	Assign {
		/// Mesh object. Default: the active one
		object: String,
		/// Group; made when it does not exist. Default: the active one
		group: String,
		/// Vertices by number. Default: the selected ones
		vertices: Vec<u32>,
		/// Weight
		weight: f32 = 1.0,
		/// mix (set) | add | subtract
		mode: String = "mix".into(),
	}
	Unassign {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: the active one
		groups: Vec<String>,
		/// Vertices by number. Default: the selected ones
		vertices: Vec<u32>,
	}
	SelectGroup {
		/// Mesh object. Default: the active one
		object: String,
		/// Group. Default: the active one
		group: String,
		/// Take the vertices out of the selection
		deselect: bool,
		/// Smallest weight that counts
		above: f32,
	}
	Lock {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: all
		groups: Vec<String>,
		/// lock | unlock | toggle | only (lock these, unlock all others)
		mode: String = "toggle".into(),
	}
	Read {
		/// Mesh object. Default: the active one
		object: String,
		/// Vertices by number
		vertices: Vec<u32>,
		/// Or: the vertex nearest to this point in object space
		position: Option<[f32; 3]>,
	}
	Normalize {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: all that bones use, or all when there is no armature
		groups: Vec<String>,
		/// Only selected vertices
		selected: bool,
		/// The active group keeps its weights, the others make room
		lock_active: bool,
	}
	NormalizeGroup {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: the active one
		groups: Vec<String>,
	}
	Limit {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: all that bones use, or all when there is no armature
		groups: Vec<String>,
		/// Only selected vertices
		selected: bool,
		/// Most groups per vertex
		limit: usize = 4,
		/// Bring the rest up to one again
		normalize: bool = true,
	}
	Clean {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: all that bones use, or all when there is no armature
		groups: Vec<String>,
		/// Only selected vertices
		selected: bool,
		/// Weights up to this are taken out
		limit: f32 = 0.01,
		/// Leave every vertex its strongest group
		keep_single: bool = true,
	}
	Smooth {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: the active one; `*` for all
		groups: Vec<String>,
		/// Only selected vertices
		selected: bool,
		/// Strength of a round
		factor: f32 = 0.5,
		/// Rounds
		repeat: usize = 1,
		/// Above 0 the group grows, below it shrinks
		expand: f32,
		/// Bring the sum of all bone groups up to one again
		normalize: bool = true,
	}
	Mirror {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: all
		groups: Vec<String>,
		/// Only selected vertices are given new weights
		selected: bool,
		/// x | y | z in object space
		axis: String = "x".into(),
		/// left_to_right (+ to -) | right_to_left | flip (both sides change places)
		direction: String = "left_to_right".into(),
		/// Groups of one side go to the groups of the other side
		flip_names: bool = true,
		/// How far a vertex may be from its mirror image
		tolerance: f32 = 0.001,
	}
	Levels {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: the active one
		groups: Vec<String>,
		/// Only selected vertices
		selected: bool,
		/// Added to the weights
		offset: f32,
		/// Factor of the weights, before the offset
		gain: f32 = 1.0,
	}
	Quantize {
		/// Mesh object. Default: the active one
		object: String,
		/// Groups by name or pattern. Default: the active one
		groups: Vec<String>,
		/// Only selected vertices
		selected: bool,
		/// Steps between 0 and 1
		steps: u32 = 4,
	}
	Transfer {
		/// Mesh objects that get weights. Default: the selected ones without the source
		objects: Vec<String>,
		/// Mesh object with good weights. Default: the active one
		from: String,
		/// Groups by name or pattern. Default: all
		groups: Vec<String>,
		/// face (between the corners of the nearest face) | vertex (of the nearest vertex) | index (same numbers)
		method: String = "face".into(),
		/// Farther away nothing is taken over; 0 = any distance
		distance: f32,
		/// Give them the same armature modifiers and parent
		armature: bool = true,
	}
	Gradient {
		/// Mesh object. Default: the active one
		object: String,
		/// Group. Default: the active one
		group: String,
		/// Where the weight begins, in object space
		start: [f32; 3],
		/// Where it ends
		end: [f32; 3] = [0.0, 0.0, 1.0],
		/// Weight at the start
		weight_start: f32 = 1.0,
		/// Weight at the end
		weight_end: f32 = 0.0,
		/// linear | radial (about the start)
		kind: String = "linear".into(),
		/// linear | smooth | sphere | root | sharp
		falloff: String = "linear".into(),
		/// mix | add | subtract | multiply
		mode: String = "mix".into(),
		/// Strength
		strength: f32 = 1.0,
		/// Only selected vertices
		selected: bool,
	}
	Paint {
		/// Mesh object. Default: the active one
		object: String,
		/// Group. Default: the active one; made when it does not exist
		group: String,
		/// The stroke in object space
		points: Vec<[f32; 3]>,
		/// Pressure of the pen at every point, 0 to 1; empty = full pressure
		pressure: Vec<f32>,
		/// Radius in object space
		radius: f32 = 0.1,
		/// How much of the change happens in the middle of the brush
		strength: f32 = 1.0,
		/// Weight that is painted
		weight: f32 = 1.0,
		falloff: Falloff,
		/// Points of the custom falloff: distance from the middle (0 to 1) and strength (0 to 1)
		curve: Vec<[f32; 2]>,
		method: Method,
		/// Distance between dabs as a share of the width of the brush
		spacing: f32 = 0.1,
		/// Length of the string on which the brush is drawn behind the points: evens out a shaky hand
		stabilize: f32,
		/// Dabs land this far from the way, as a share of the radius
		jitter: f32,
		/// Pressure changes the radius
		pressure_radius: bool,
		/// Pressure changes the strength
		pressure_strength: bool = true,
		texture: Texture,
		/// mix | add | subtract | multiply | lighten | darken | blur | average
		mode: String = "mix".into(),
		/// The points lie on the mesh as it is seen at this frame, with shape keys and deforming modifiers
		posed: bool,
		/// Only vertices whose normal does not look away from this direction (towards the eye)
		facing: Option<[f32; 3]>,
		/// Only selected vertices
		selected: bool,
		/// The other groups of bones make room. Default: scene/tools/extra/auto_normalize
		normalize: Option<bool>,
		/// Paint the other side too. Default: the X mirror setting of the scene
		mirror: Option<bool>,
	}
	Fill {
		/// Mesh object. Default: the active one
		object: String,
		/// Group. Default: the active one
		group: String,
		/// Weight
		weight: f32 = 1.0,
		/// Only selected vertices
		selected: bool,
	}
	Active {
		/// Mesh object. Default: the active one
		object: String,
		/// Group
		group: String,
	}
}

const LOCKS: &str = "locked_groups";
fn locks(m: &Mesh) -> Vec<String> {
	match m.props.get(LOCKS) {
		Some(Value::List(l)) => l.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
		_ => Vec::new(),
	}
}
fn full(g: &str) -> String {
	format!("{}{g}", attr::GROUP)
}
/// The armature that moves a mesh, by its modifier.
pub fn moved_by(doc: &Document, o: Id<Object>) -> Option<(Id<Object>, Arc<Rig>)> {
	let x = doc.objects.get(o)?;
	let a = x.modifiers.iter().filter(|m| m.kind == "armature").find_map(|m| m.params.get("object")?.as_ref()?.id::<Object>())?;
	Some((a, rig_of(doc, doc.objects.get(a)?.data_id::<Armature>()?)?))
}
/// Groups that bones use; all of them when no armature moves the mesh.
fn bone_groups(s: &Session, o: Id<Object>, m: &Mesh) -> Vec<String> {
	let all = m.group_names();
	match moved_by(&s.doc, o) {
		Some((_, r)) => all.into_iter().filter(|g| r.bone(g).is_some_and(|i| r.deform[i])).collect(),
		None => all,
	}
}
/// In weight painting the bone that was clicked says which group is meant.
fn active_group(s: &Session, o: Id<Object>, m: &Mesh) -> Result<String> {
	if s.mode == Mode::WeightPaint
		&& let Some((a, r)) = moved_by(&s.doc, o)
		&& let Some(b) = s.doc.objects.get(a).and_then(|a| s.doc.armatures.get(a.data_id()?)).map(|a| a.active_bone.clone()).filter(|b| r.bone(b).is_some())
		&& m.active_group.is_empty()
	{
		return Ok(b);
	}
	if m.active_group.is_empty() {
		let all = m.group_names();
		bail!("{}", if all.is_empty() { "the mesh has no vertex groups yet; weights.add_group makes one".into() } else { format!("name a group; there are {}", all.join(", ")) });
	}
	Ok(m.active_group.clone())
}
fn choose(all: &[String], want: &[String]) -> Result<Vec<String>> {
	for w in want {
		if !all.iter().any(|g| g == w || commands::wild(w, g)) {
			bail!("no vertex group '{w}'; there are {}", if all.is_empty() { "none".into() } else { all.join(", ") });
		}
	}
	Ok(all.iter().filter(|g| want.iter().any(|w| *g == w || commands::wild(w, g))).cloned().collect())
}
fn chosen(s: &Session, o: Id<Object>, m: &Mesh, groups: &[String]) -> Result<Vec<String>> {
	if groups.is_empty() { choose(&m.group_names(), &[active_group(s, o, m)?]) } else { choose(&m.group_names(), groups) }
}
/// Weights taken out of a mesh to be worked on.
struct Work {
	mesh: Id<Mesh>,
	names: Vec<String>,
	cols: Vec<Vec<f32>>,
	locked: Vec<bool>,
	sel: Option<Buf<u8>>,
}
impl Work {
	fn new(s: &Session, id: Id<Mesh>, names: Vec<String>, selected: bool) -> Result<Work> {
		let m = s.doc.meshes.get(id).unwrap();
		if names.is_empty() {
			bail!("the mesh has no vertex groups to work on");
		}
		let l = locks(m);
		let sel = if selected { Some(m.bools(attr::SEL_VERT).cloned().filter(|b| b.contains(&1)).ok_or_else(|| anyhow!("no vertex is selected"))?) } else { None };
		Ok(Work { mesh: id, cols: names.iter().map(|g| m.group(g).map_or_else(|| vec![0.0; m.verts()], |b| b.to_vec())).collect(), locked: names.iter().map(|n| l.contains(n)).collect(), names, sel })
	}
	fn on(&self) -> impl Fn(usize) -> bool + Sync + use<> {
		let s = self.sel.clone();
		move |i| s.as_ref().is_none_or(|s| s[i] != 0)
	}
	/// Write back what has changed; returns the number of groups.
	fn store(self, s: &mut Session) -> usize {
		put(s.doc.meshes.get_mut(self.mesh).unwrap(), self.names, self.cols)
	}
	fn unlocked(&self) -> Result<()> {
		if self.locked.iter().all(|l| *l) {
			bail!("{} locked (weights.lock)", if self.names.len() == 1 { format!("group '{}' is", self.names[0]) } else { "all these groups are".into() });
		}
		Ok(())
	}
}
fn put(m: &mut Mesh, names: Vec<String>, cols: Vec<Vec<f32>>) -> usize {
	// groups without weight share one array of zeros
	let mut zero: Option<Buf<f32>> = None;
	let mut n = 0;
	for (g, c) in names.into_iter().zip(cols) {
		if m.group(&g).is_some_and(|o| o[..] == c[..]) {
			continue;
		}
		n += 1;
		let b = if c.iter().all(|w| *w == 0.0) { zero.get_or_insert_with(|| c.into()).clone() } else { c.into() };
		m.set_attr(&full(&g), Domain::Vertex, AttrData::F32(b));
	}
	n
}
fn mix(mode: &str, old: f32, w: f32, f: f32) -> f32 {
	let to = match mode {
		"add" => return (old + w * f).clamp(0.0, 1.0),
		"subtract" => return (old - w * f).clamp(0.0, 1.0),
		"multiply" => old * w,
		"lighten" => old.max(w),
		"darken" => old.min(w),
		_ => w,
	};
	(old + (to - old) * f).clamp(0.0, 1.0)
}
fn known_mode(m: &str, l: &[&str]) -> Result<()> {
	if l.contains(&m) { Ok(()) } else { bail!("mode: '{m}' is not one of {}", l.join(", ")) }
}
fn chosen_verts(m: &Mesh, list: &[u32]) -> Result<Vec<usize>> {
	if let Some(v) = list.iter().find(|v| **v as usize >= m.verts()) {
		bail!("there is no vertex {v}; the mesh has {}", m.verts());
	}
	if !list.is_empty() {
		return Ok(list.iter().map(|v| *v as usize).collect());
	}
	let l: Vec<usize> = m.bools(attr::SEL_VERT).map(|b| (0..b.len()).filter(|i| b[*i] != 0).collect()).unwrap_or_default();
	if l.is_empty() {
		bail!("no vertex is selected; name some with `vertices`");
	}
	Ok(l)
}

// ---- binding

fn bind(s: &mut Session, a: Bind) -> Result<Json> {
	let is_arm = |s: &Session, o: Id<Object>| s.doc.objects.get(o).is_some_and(|o| o.data_id::<Armature>().is_some());
	let arm = if a.armature.is_empty() { s.doc.active().filter(|o| is_arm(s, *o)).or_else(|| s.doc.selected().into_iter().find(|o| is_arm(s, *o))).ok_or_else(|| anyhow!("select an armature too, or name it with `armature`"))? } else { armature(s, &a.armature)?.0 };
	let meshes: Vec<Id<Object>> = s.targets(&a.meshes)?.into_iter().filter(|o| s.doc.objects.get(*o).unwrap().data_id::<Mesh>().is_some()).collect();
	if meshes.is_empty() {
		bail!("select the meshes that should follow the armature, or name them with `meshes`");
	}
	if !matches!(a.method.as_str(), "heat" | "envelope" | "nearest" | "empty" | "keep") {
		bail!("method: '{}' is not one of heat, envelope, nearest, empty, keep", a.method);
	}
	let rig = rig_of(&s.doc, s.doc.objects.get(arm).unwrap().data_id().unwrap()).unwrap();
	let deform: Vec<usize> = (0..rig.len()).filter(|i| rig.deform[*i]).collect();
	if deform.is_empty() {
		bail!("the armature has no bone that deforms");
	}
	let world = World::new(&s.doc);
	let mut out = Vec::new();
	for o in meshes {
		let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap();
		let to = world.matrix(o).inverse() * world.matrix(arm);
		let mut lost = 0;
		if a.method != "keep" {
			let m = s.doc.meshes.get(id).unwrap();
			let which: Vec<usize> = if a.bones.is_empty() { deform.clone() } else { let l = crate::keys::pick_names(&rig.names, &a.bones)?; deform.iter().copied().filter(|i| l.contains(&rig.names[*i])).collect() };
			if which.is_empty() {
				bail!("none of these bones deforms");
			}
			// others stay as they are when only some bones are worked out
			let all: Vec<String> = deform.iter().map(|i| rig.names[*i].clone()).collect();
			let rods: Vec<Rod> = deform.iter().map(|i| Rod { a: to.transform_point3(rig.rest[*i].w_axis.truncate()), b: to.transform_point3(solve::tail(&rig, &rig.rest, *i)) }).collect();
			let mut c = match a.method.as_str() {
				"heat" => wt::heat(m, &rods),
				"envelope" => {
					let back = to.inverse();
					deform.par_iter().map(|i| m.positions.iter().map(|p| skin::envelope(&rig, *i, back.transform_point3(*p)).min(1.0)).collect()).collect()
				}
				"nearest" => wt::nearest(&m.positions, &rods),
				_ => vec![vec![0.0; m.verts()]; deform.len()],
			};
			if a.method != "empty" {
				let free = vec![false; c.len()];
				let miss: Vec<bool> = (0..m.verts()).into_par_iter().map(|v| c.iter().map(|c| c[v]).sum::<f32>() <= 1e-6).collect();
				lost = miss.iter().filter(|x| **x).count();
				// what no bone reaches follows the nearest one
				let p = &m.positions;
				let near = |v: usize| (0..rods.len()).min_by(|x, y| rods[*x].near(p[v]).distance_squared(p[v]).total_cmp(&rods[*y].near(p[v]).distance_squared(p[v]))).unwrap();
				let most = if a.limit == 0 { usize::MAX } else { a.limit };
				let tidy = |v: usize, r: &mut [f32]| {
					if miss[v] {
						r[near(v)] = 1.0;
					}
					wt::normalize_row(r, &free);
					wt::fade_row(r, most, a.clean);
					wt::normalize_row(r, &free);
				};
				if a.smooth > 0 {
					wt::rows(&mut c, &|v| miss[v], |v, r| r[near(v)] = 1.0);
					wt::smooth(m, &mut c, &|_| true, 0.5, a.smooth.min(1000), 0.0);
				}
				wt::rows(&mut c, &|_| true, tidy);
			}
			let m = s.doc.meshes.get_mut(id).unwrap();
			if which.len() < deform.len() {
				let l: Vec<bool> = deform.iter().map(|i| which.contains(i)).collect();
				for (k, g) in all.iter().enumerate().filter(|k| !l[k.0]) {
					c[k] = m.group(g).map_or_else(|| vec![0.0; c[k].len()], |b| b.to_vec());
				}
				wt::normalize(&mut c, &l, &|_| true);
			}
			put(m, all, c);
			if m.active_group.is_empty() {
				m.active_group = rig.names[deform[0]].clone();
			}
		}
		// the modifier and the parent
		let d = defs::def(DefKind::Modifier, "armature").unwrap();
		let mut p = commands::fill_params(&s.doc, &d, &Default::default())?;
		p.insert("object".into(), Value::Ref(arm.into()));
		p.insert("preserve_volume".into(), a.preserve_volume.into());
		let x = s.doc.objects.get_mut(o).unwrap();
		if !x.modifiers.iter().any(|m| m.kind == "armature" && m.params.get("object").and_then(Value::as_ref) == Some(arm.into())) {
			let name = names::unique(&d.label, |n| x.modifiers.iter().any(|m| m.name == n));
			// before the subdivision: fewer vertices to move, and joints get smooth
			let at = x.modifiers.iter().rposition(|m| m.kind != "subdivision").map_or(0, |i| i + 1);
			x.modifiers.insert(at, Modifier { name, kind: d.id.clone(), params: p, ..Default::default() });
		}
		if a.parent && x.parent != arm {
			let (w, r) = (world.matrix(o), world.matrix(arm));
			let mut q = arm;
			while let Some(y) = s.doc.objects.get(q) {
				if q == o {
					bail!("'{}' carries the armature; it cannot be its child too (parent: false)", y.name);
				}
				q = y.parent;
			}
			let x = s.doc.objects.get_mut(o).unwrap();
			(x.parent, x.parent_bone, x.parent_inverse) = (arm, String::new(), r.inverse());
			x.set_basis(w);
		}
		let x = s.doc.objects.get(o).unwrap();
		out.push(json!({ "mesh": x.name, "vertices": s.doc.meshes.get(id).unwrap().verts(), "bones": deform.len(), "unreached": lost }));
	}
	Ok(json!(out))
}

// ---- painting

fn normals(m: &Mesh, p: &[Vec3]) -> Vec<Vec3> {
	let mut n = vec![Vec3::ZERO; p.len()];
	for f in 0..m.faces() {
		let v = m.face_verts(f);
		let k = r3d_core::newell(v.iter().map(|v| p[*v as usize]));
		v.iter().for_each(|v| n[*v as usize] += k);
	}
	n
}
/// Places of the vertices on the screen, remembered from one dab of a stroke to the next.
#[derive(Default)]
struct Seen(Option<(u64, Id<Object>, Buf<Vec3>, Arc<Grid>)>);
fn seen(s: &mut Session, o: Id<Object>, id: Id<Mesh>) -> (Buf<Vec3>, Arc<Grid>) {
	let now = s.doc.stamp();
	if let Some((k, x, p, g)) = &s.ext::<Seen>().0
		&& (*k, *x) == (now, o)
	{
		return (p.clone(), g.clone());
	}
	let e = r3d_eval::Evaluator::new();
	let opt = r3d_eval::Options { time: s.doc.active_scene().frame, render: false, aspect: 1.0, camera: Id::NONE };
	let mut d = e.at(&s.doc, opt.time);
	let n = s.doc.meshes.get(id).unwrap().verts();
	let whole = |d: &Document| e.geometry(d, &World::new(d), o, &opt).and_then(|g| g.mesh.as_ref().map(|m| m.positions.clone())).filter(|p| p.len() == n);
	let pos = whole(&d).unwrap_or_else(|| {
		// some modifier makes other vertices: only those that leave their number alone count
		let all = std::mem::take(&mut d.objects.get_mut(o).unwrap().modifiers);
		let mut best = whole(&d);
		for m in all {
			d.objects.get_mut(o).unwrap().modifiers.push(m);
			match whole(&d) {
				Some(p) => best = Some(p),
				None => drop(d.objects.get_mut(o).unwrap().modifiers.pop()),
			}
		}
		best.unwrap_or_else(|| s.doc.meshes.get(id).unwrap().positions.clone())
	});
	let g = grid_of(&pos);
	s.ext::<Seen>().0 = Some((now, o, pos.clone(), g.clone()));
	(pos, g)
}
/// The brush and its dabs, the same ones other brushes have.
fn dabs(doc: &Document, a: &Paint, size: f32) -> Result<(Aim, Vec<Dab>)> {
	let way = Way {
		radius: a.radius,
		strength: Some(a.strength),
		falloff: Some(a.falloff),
		curve: a.curve.clone(),
		method: a.method,
		spacing: Some(a.spacing),
		stabilize: a.stabilize,
		jitter: a.jitter,
		pressure_radius: a.pressure_radius,
		pressure_strength: a.pressure_strength,
		texture: a.texture.clone(),
		..Default::default()
	};
	let mut aim = Aim::new(doc, &way, size, Usual { strength: 1.0, spacing: 0.1, falloff: Falloff::Smooth, round: 1.0 })?;
	aim.smooth_out();
	let n = a.facing.map_or(Vec3::Z, |f| v3(f).normalize_or(Vec3::Z));
	let mut l: Vec<Place> = Vec::new();
	for (i, p) in a.points.iter().enumerate() {
		l.extend(aim.path.feed(v3(*p), a.pressure.get(i).or(a.pressure.last()).copied().unwrap_or(1.0)));
	}
	l.extend(aim.path.finish());
	if let (Method::Anchored, Some(a), Some(b)) = (a.method, aim.path.first, aim.path.end()) {
		aim.r = a.distance(b).max(1e-6);
		l.push(Place { p: a, pressure: 1.0, step: Vec3::ZERO, n: 0 });
	} else if let (Some(e), Some(last)) = (aim.path.end(), l.last().copied()) {
		// right up to where the pointer is
		if e.distance(last.p) > a.radius * 1e-3 {
			l.push(Place { p: e, pressure: last.pressure, step: e - last.p, n: last.n + 1 });
		}
	}
	let dabs = l.iter().map(|d| { let r = aim.radius(d.pressure); let c = aim.scatter(d, r); Dab { c, n, mid: c, axes: frame(n, d.step), step: d.step, r, s: aim.amount(d.pressure), roll: aim.roll(d.n) } }).collect();
	Ok((aim, dabs))
}
fn paint(s: &mut Session, a: Paint) -> Result<Json> {
	known_mode(&a.mode, &["mix", "add", "subtract", "multiply", "lighten", "darken", "blur", "average"])?;
	if a.points.is_empty() || a.radius <= 0.0 {
		bail!("a stroke needs `points` and a `radius` above 0");
	}
	let (o, id) = mesh(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap();
	let group = if a.group.is_empty() { active_group(s, o, m)? } else { a.group.clone() };
	let held = locks(m);
	if held.contains(&group) {
		bail!("group '{group}' is locked (weights.lock)");
	}
	let tools = &s.doc.active_scene().tools;
	let auto = a.normalize.unwrap_or_else(|| tools.extra.get("auto_normalize").and_then(Value::as_bool).unwrap_or(false));
	let mirror = a.mirror.unwrap_or(tools.mirror_x);
	let sel = if a.selected { Some(m.bools(attr::SEL_VERT).cloned().ok_or_else(|| anyhow!("no vertex is selected"))?) } else { None };
	let (pos, grid) = if a.posed { seen(s, o, id) } else { (m.positions.clone(), grid_of(&m.positions)) };
	let m = s.doc.meshes.get(id).unwrap();
	let (aim, dabs) = dabs(&s.doc, &a, 1.0)?;
	let mut strokes = vec![(group.clone(), dabs.clone())];
	if mirror {
		let f = |v: Vec3| v * bone_edit::FLIP;
		strokes.push((names::flip(&group), dabs.iter().map(|d| Dab { c: f(d.c), n: f(d.n), mid: f(d.mid), axes: (f(d.axes.0), f(d.axes.1)), step: f(d.step), ..*d }).collect()));
	}
	let side = a.facing.map(|d| (v3(d), normals(m, &pos)));
	let hood = matches!(a.mode.as_str(), "blur" | "average").then(|| wt::neighbours(m));
	let rivals: Vec<String> = if auto { bone_groups(s, o, m) } else { Vec::new() };
	let mut touched = 0;
	for (k, (g, dabs)) in strokes.into_iter().enumerate() {
		if held.contains(&g) {
			continue;
		}
		// the strongest dab counts: a stroke that crosses itself is not stronger there
		let flip = if k == 1 { bone_edit::FLIP } else { Vec3::ONE };
		let mut near: FxHashMap<u32, f32> = FxHashMap::default();
		for d in &dabs {
			// with the way to the last dab
			let back = if aim.sweep { d.step * 0.5 } else { Vec3::ZERO };
			grid.near(d.c - back, d.r + back.length(), |i| {
				if sel.as_ref().is_none_or(|s| s[i as usize] != 0) && side.as_ref().is_none_or(|(d, n)| n[i as usize].dot(*d * flip) > 0.0) {
					let w = aim.weight(pos[i as usize], || Vec3::Z, d) * d.s;
					if w > 0.0 {
						near.entry(i).and_modify(|x| *x = x.max(w)).or_insert(w);
					}
				}
			});
		}
		let list: Vec<(usize, f32)> = near.into_iter().map(|(i, w)| (i as usize, w)).collect();
		let m = s.doc.meshes.get_mut(id).unwrap();
		if m.group(&g).is_none() {
			let n = m.verts();
			m.set_attr(&full(&g), Domain::Vertex, AttrData::F32(vec![0.0; n].into()));
		}
		if list.is_empty() {
			continue;
		}
		touched += list.len();
		let old = m.group(&g).unwrap().clone();
		let mean = list.iter().map(|(i, f)| old[*i] * f).sum::<f32>() / list.iter().map(|x| x.1).sum::<f32>();
		let new: Vec<(usize, f32)> = list
			.iter()
			.map(|&(i, f)| {
				let w = match (a.mode.as_str(), &hood) {
					("blur", Some((start, to))) => {
						let l = &to[start[i] as usize..start[i + 1] as usize];
						let v = if l.is_empty() { old[i] } else { l.iter().map(|k| old[*k as usize]).sum::<f32>() / l.len() as f32 };
						old[i] + (v - old[i]) * f.min(1.0)
					}
					("average", _) => old[i] + (mean - old[i]) * f.min(1.0),
					(mode, _) => mix(mode, old[i], a.weight, f.min(1.0)),
				};
				(i, w)
			})
			.collect();
		drop(old);
		let Some(AttrData::F32(b)) = m.attrs.get_mut(&full(&g)).map(|a| &mut a.data) else { bail!("group '{g}' is damaged") };
		let b = b.make_mut();
		new.iter().for_each(|(i, w)| b[*i] = *w);
		if auto && rivals.contains(&g) {
			// what was painted stays, the others share the rest
			let others: Vec<&String> = rivals.iter().filter(|r| **r != g).collect();
			let fixed: Vec<bool> = others.iter().map(|r| held.contains(r)).collect();
			let bufs: Vec<Buf<f32>> = others.iter().map(|r| m.group(r).unwrap().clone()).collect();
			let mut change: Vec<Vec<(usize, f32)>> = vec![Vec::new(); others.len()];
			for (i, w) in &new {
				let (mut keep, mut free) = (*w, 0.0);
				for (b, l) in bufs.iter().zip(&fixed) {
					*if *l { &mut keep } else { &mut free } += b[*i];
				}
				if free > 0.0 {
					let k = (1.0 - keep).max(0.0) / free;
					if (k - 1.0).abs() > 1e-6 {
						for (j, b) in bufs.iter().enumerate().filter(|j| !fixed[j.0] && j.1[*i] > 0.0) {
							change[j].push((*i, b[*i] * k));
						}
					}
				}
			}
			drop(bufs);
			for (r, c) in others.iter().zip(change).filter(|c| !c.1.is_empty()) {
				if let Some(AttrData::F32(b)) = m.attrs.get_mut(&full(r)).map(|a| &mut a.data) {
					let b = b.make_mut();
					c.into_iter().for_each(|(i, w)| b[i] = w);
				}
			}
		}
	}
	s.doc.meshes.get_mut(id).unwrap().active_group = group;
	Ok(json!({ "vertices": touched }))
}

/// Change every weight of some groups by a formula.
fn formula(s: &mut Session, object: &str, groups: &[String], selected: bool, f: impl Fn(f32) -> f32 + Sync) -> Result<Json> {
	let (o, id) = mesh(s, object)?;
	let l = chosen(s, o, s.doc.meshes.get(id).unwrap(), groups)?;
	let mut w = Work::new(s, id, l, selected)?;
	w.unlocked()?;
	let on = w.on();
	for (c, _) in w.cols.iter_mut().zip(&w.locked).filter(|c| !c.1) {
		c.par_iter_mut().enumerate().with_min_len(8192).filter(|(i, _)| on(*i)).for_each(|(_, w)| *w = f(*w).clamp(0.0, 1.0));
	}
	Ok(json!({ "groups": w.store(s) }))
}
/// Groups meant by "all": those of the bones. Others that bones use are held fast when only some are named.
fn all_or(s: &Session, o: Id<Object>, id: Id<Mesh>, groups: &[String], selected: bool) -> Result<Work> {
	let m = s.doc.meshes.get(id).unwrap();
	let l = if groups.is_empty() { bone_groups(s, o, m) } else { choose(&m.group_names(), groups)? };
	Work::new(s, id, l, selected)
}
fn mirror(s: &mut Session, a: Mirror) -> Result<Json> {
	let (_, id) = mesh(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap();
	let axis = ["x", "y", "z"].iter().position(|x| *x == a.axis).ok_or_else(|| anyhow!("axis: '{}' is not one of x, y, z", a.axis))?;
	let sign = match a.direction.as_str() {
		"left_to_right" => 1.0,
		"right_to_left" => -1.0,
		"flip" => 0.0,
		d => bail!("direction: '{d}' is not one of left_to_right, right_to_left, flip"),
	};
	let all = m.group_names();
	let mut l = if a.groups.is_empty() { all.clone() } else { choose(&all, &a.groups)? };
	if a.flip_names {
		for g in l.clone() {
			let f = names::flip(&g);
			if !l.contains(&f) {
				l.push(f);
			}
		}
	}
	let map = wt::mirror_map(&m.positions, axis, a.tolerance);
	let p = m.positions.clone();
	let mut w = Work::new(s, id, l, a.selected)?;
	let on = w.on();
	let partner: Vec<usize> = w.names.iter().map(|g| if a.flip_names { let f = names::flip(g); w.names.iter().position(|x| *x == f).unwrap() } else { w.names.iter().position(|x| x == g).unwrap() }).collect();
	let old = w.cols.clone();
	let edge = a.tolerance.max(1e-6);
	let lost = std::sync::atomic::AtomicUsize::new(0);
	w.cols.par_iter_mut().enumerate().for_each(|(k, c)| {
		let from = &old[partner[k]];
		let mut miss = 0;
		for (i, w) in c.iter_mut().enumerate() {
			// vertices on the side that gives stay as they are; those in the middle become even
			let x = p[i][axis] * sign;
			if !on(i) || x > edge {
				continue;
			}
			match map[i] {
				Some(j) if sign != 0.0 && p[i][axis].abs() <= edge => *w = (*w + from[j as usize]) * 0.5,
				Some(j) => *w = from[j as usize],
				None => miss += 1,
			}
		}
		if k == 0 {
			lost.store(miss, std::sync::atomic::Ordering::Relaxed);
		}
	});
	for (k, _) in w.locked.iter().enumerate().filter(|l| *l.1) {
		w.cols[k].clone_from(&old[k]);
	}
	let n = w.store(s);
	Ok(json!({ "groups": n, "without_image": lost.into_inner() }))
}
fn transfer(s: &mut Session, a: Transfer) -> Result<Json> {
	let (src, from) = mesh(s, &a.from)?;
	let m = s.doc.meshes.get(from).unwrap();
	let l = if a.groups.is_empty() { m.group_names() } else { choose(&m.group_names(), &a.groups)? };
	if l.is_empty() {
		bail!("'{}' has no vertex groups to give", s.doc.objects.get(src).unwrap().name);
	}
	let to: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|o| *o != src && s.doc.objects.get(*o).unwrap().data_id::<Mesh>().is_some_and(|m| m != from)).collect();
	if to.is_empty() {
		bail!("select the meshes that should get the weights, or name them with `objects`");
	}
	if !matches!(a.method.as_str(), "face" | "vertex" | "index") {
		bail!("method: '{}' is not one of face, vertex, index", a.method);
	}
	let world = World::new(&s.doc);
	let far = if a.distance > 0.0 { a.distance } else { f32::MAX };
	let mut out = Vec::new();
	for o in to {
		let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap();
		let (m, t) = (s.doc.meshes.get(from).unwrap(), s.doc.meshes.get(id).unwrap());
		let c: Vec<&[f32]> = l.iter().map(|g| &m.group(g).unwrap()[..]).collect();
		let new = if a.method == "index" {
			if t.verts() != m.verts() {
				bail!("'{}' has {} vertices, not {}; take the method face", s.doc.objects.get(o).unwrap().name, t.verts(), m.verts());
			}
			c.iter().map(|c| c.to_vec()).collect()
		} else {
			wt::transfer(m, &c, &t.positions, world.matrix(src).inverse() * world.matrix(o), a.method == "vertex", far)
		};
		let n = put(s.doc.meshes.get_mut(id).unwrap(), l.clone(), new);
		if a.armature {
			let x = s.doc.objects.get(src).unwrap();
			let mods: Vec<Modifier> = x.modifiers.iter().filter(|m| m.kind == "armature").cloned().collect();
			let (p, w) = (x.parent, world.matrix(o));
			let x = s.doc.objects.get_mut(o).unwrap();
			for k in mods {
				if !x.modifiers.iter().any(|m| m.kind == "armature" && m.params.get("object") == k.params.get("object")) {
					let at = x.modifiers.iter().rposition(|m| m.kind != "subdivision").map_or(0, |i| i + 1);
					x.modifiers.insert(at, k);
				}
			}
			if x.parent == Id::NONE && p != Id::NONE && p != o {
				(x.parent, x.parent_inverse) = (p, world.matrix(p).inverse());
				x.set_basis(w);
			}
		}
		out.push(json!({ "object": s.doc.objects.get(o).unwrap().name, "groups": n }));
	}
	Ok(json!(out))
}
fn gradient(s: &mut Session, a: Gradient) -> Result<Json> {
	known_mode(&a.mode, &["mix", "add", "subtract", "multiply"])?;
	let fall = Fade::named(&a.falloff).ok_or_else(|| anyhow!("falloff: '{}' is not one of linear, smooth, sphere, root, sharp", a.falloff))?;
	let (o, id) = mesh(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap();
	let g = if a.group.is_empty() { active_group(s, o, m)? } else { a.group.clone() };
	let p = m.positions.clone();
	let (x, y) = (v3(a.start), v3(a.end));
	let d = y - x;
	if d.length() < 1e-9 {
		bail!("start and end are at the same place");
	}
	let radial = match a.kind.as_str() {
		"linear" => false,
		"radial" => true,
		k => bail!("kind: '{k}' is not one of linear, radial"),
	};
	let mut w = Work::new(s, id, vec![g], a.selected)?;
	w.unlocked()?;
	let on = w.on();
	w.cols[0].par_iter_mut().enumerate().with_min_len(8192).filter(|(i, _)| on(*i)).for_each(|(i, w)| {
		let u = if radial { p[i].distance(x) / d.length() } else { (p[i] - x).dot(d) / d.length_squared() };
		let k = fall.at(u.max(0.0));
		*w = mix(&a.mode, *w, a.weight_end + (a.weight_start - a.weight_end) * k, a.strength);
	});
	Ok(json!({ "groups": w.store(s) }))
}

pub fn register(r: &mut Registry) {
	r.add::<Bind, _, _>("armature.bind", "Bind to Armature", "Let meshes follow an armature: works out weights, adds the armature modifier and makes the armature the parent. The usual way after placing bones into a character.", bind).menu("Object/Parent");
	r.add::<Read, _, _>("weights.list", "List Weights", "Vertex groups with their size; or the weights of single vertices.", |s, a| {
		let (_, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let held = locks(m);
		let mut v = a.vertices.clone();
		if let Some(p) = a.position {
			let p = v3(p);
			v.extend((0..m.verts()).min_by(|x, y| m.positions[*x].distance_squared(p).total_cmp(&m.positions[*y].distance_squared(p))).map(|i| i as u32));
		}
		if v.is_empty() {
			let l: Vec<Json> = m.group_names().iter().map(|g| { let w = m.group(g).unwrap(); json!({ "name": g, "vertices": w.iter().filter(|w| **w > 0.0).count(), "max": w.iter().copied().fold(0.0, f32::max), "locked": held.contains(g) }) }).collect();
			return Ok(json!({ "active": m.active_group, "groups": l }));
		}
		chosen_verts(m, &v)?;
		let l: Vec<Json> = v.iter().map(|v| json!({ "vertex": v, "weights": m.group_names().iter().filter_map(|g| Some((g.clone(), m.group(g)?[*v as usize]))).filter(|x| x.1 > 0.0).collect::<std::collections::BTreeMap<_, _>>() })).collect();
		Ok(json!(l))
	})
	.no_undo();
	r.add::<Group, _, _>("weights.add_group", "Add Vertex Group", "Make a vertex group and the active one.", |s, a| {
		let (_, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get_mut(id).unwrap();
		let name = names::unique(&a.group, |n| m.group(n).is_some());
		let mut c = vec![0.0; m.verts()];
		if a.weight.is_some() || !a.vertices.is_empty() {
			chosen_verts(m, &a.vertices)?.into_iter().for_each(|i| c[i] = a.weight.unwrap_or(1.0).clamp(0.0, 1.0));
		}
		m.set_attr(&full(&name), Domain::Vertex, AttrData::F32(c.into()));
		m.active_group = name.clone();
		Ok(json!({ "group": name }))
	})
	.menu("Weights/Vertex Groups")
	.poll(need_mesh);
	r.add::<Active, _, _>("weights.set_active", "Set Active Vertex Group", "Choose the group that is painted.", |s, a| {
		let (_, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let g = choose(&m.group_names(), std::slice::from_ref(&a.group))?[0].clone();
		s.doc.meshes.get_mut(id).unwrap().active_group = g;
		Ok(())
	});
	r.add::<RemoveGroups, _, _>("weights.remove_group", "Remove Vertex Groups", "Remove vertex groups.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let l = if a.unused { m.group_names().into_iter().filter(|g| m.group(g).unwrap().iter().all(|w| *w == 0.0)).collect() } else { chosen(s, o, m, &a.groups)? };
		let m = s.doc.meshes.get_mut(id).unwrap();
		for g in &l {
			m.attrs.remove(&full(g));
		}
		if l.contains(&m.active_group) {
			m.active_group = m.group_names().first().cloned().unwrap_or_default();
		}
		Ok(json!({ "groups": l }))
	})
	.menu("Weights/Vertex Groups")
	.poll(need_mesh);
	r.add::<RenameGroup, _, _>("weights.rename_group", "Rename Vertex Group", "Give a vertex group another name. Bones move the group that has their name.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let old = chosen(s, o, m, &if a.group.is_empty() { vec![] } else { vec![a.group.clone()] })?[0].clone();
		if a.name.trim().is_empty() {
			bail!("a group needs a name");
		}
		let new = if a.name == old { old.clone() } else { names::unique(&a.name, |n| m.group(n).is_some()) };
		let m = s.doc.meshes.get_mut(id).unwrap();
		bone_edit::rename_groups(m, &[(old.clone(), new.clone())].into_iter().collect());
		if m.active_group == old {
			m.active_group = new.clone();
		}
		for k in &mut m.shape_keys {
			if k.vertex_group == old {
				k.vertex_group = new.clone();
			}
		}
		let users: Vec<Id<Object>> = s.doc.objects.iter().filter(|x| x.1.data_id::<Mesh>() == Some(id)).map(|x| x.0).collect();
		for o in users {
			if s.doc.objects.get(o).unwrap().modifiers.iter().any(|m| m.params.get("vertex_group").and_then(Value::as_str) == Some(old.as_str())) {
				for k in &mut s.doc.objects.get_mut(o).unwrap().modifiers {
					if k.params.get("vertex_group").and_then(Value::as_str) == Some(old.as_str()) {
						k.params.insert("vertex_group".into(), new.as_str().into());
					}
				}
			}
		}
		Ok(json!({ "group": new }))
	});
	r.add::<Assign, _, _>("weights.assign", "Assign to Vertex Group", "Give vertices a weight in a group.", |s, a| {
		known_mode(&a.mode, &["mix", "add", "subtract"])?;
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let g = if a.group.is_empty() { active_group(s, o, m).unwrap_or_else(|_| "Group".into()) } else { a.group.clone() };
		let l = chosen_verts(m, &a.vertices)?;
		let mut w = Work::new(s, id, vec![g.clone()], false)?;
		w.unlocked()?;
		for i in &l {
			w.cols[0][*i] = mix(&a.mode, w.cols[0][*i], a.weight, 1.0);
		}
		w.store(s);
		s.doc.meshes.get_mut(id).unwrap().active_group = g.clone();
		Ok(json!({ "group": g, "vertices": l.len() }))
	})
	.menu("Weights/Vertex Groups")
	.poll(need_mesh);
	r.add::<Unassign, _, _>("weights.unassign", "Remove from Vertex Groups", "Take vertices out of groups.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let v = chosen_verts(m, &a.vertices)?;
		let mut w = Work::new(s, id, chosen(s, o, m, &a.groups)?, false)?;
		w.unlocked()?;
		for (c, _) in w.cols.iter_mut().zip(&w.locked).filter(|c| !c.1) {
			v.iter().for_each(|i| c[*i] = 0.0);
		}
		Ok(json!({ "groups": w.store(s) }))
	})
	.keys(&["edit:Ctrl+Alt+G"])
	.menu("Weights/Vertex Groups")
	.poll(need_mesh);
	r.add::<SelectGroup, _, _>("weights.select", "Select Vertex Group", "Select the vertices of a group, or take them out of the selection.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let g = chosen(s, o, m, &if a.group.is_empty() { vec![] } else { vec![a.group.clone()] })?[0].clone();
		let w = m.group(&g).unwrap().clone();
		let mut b = m.bools(attr::SEL_VERT).map_or_else(|| vec![0; m.verts()], |b| b.to_vec());
		b.iter_mut().zip(&w).filter(|x| *x.1 > a.above).for_each(|x| *x.0 = !a.deselect as u8);
		// edges and faces go with their vertices
		let e: Vec<u8> = m.edges.iter().map(|e| (b[e[0] as usize] & b[e[1] as usize] != 0) as u8).collect();
		let f: Vec<u8> = (0..m.faces()).map(|f| m.face_verts(f).iter().all(|v| b[*v as usize] != 0) as u8).collect();
		let n = b.iter().filter(|b| **b != 0).count();
		let m = s.doc.meshes.get_mut(id).unwrap();
		m.set_attr(attr::SEL_VERT, Domain::Vertex, AttrData::Bool(b.into()));
		m.set_attr(attr::SEL_EDGE, Domain::Edge, AttrData::Bool(e.into()));
		m.set_attr(attr::SEL_FACE, Domain::Face, AttrData::Bool(f.into()));
		Ok(json!({ "selected": n }))
	})
	.menu("Weights/Vertex Groups")
	.poll(need_mesh);
	r.add::<Lock, _, _>("weights.lock", "Lock Vertex Groups", "Locked groups are not changed by any weight tool.", |s, a| {
		let (_, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let all = m.group_names();
		let l = if a.groups.is_empty() { all.clone() } else { choose(&all, &a.groups)? };
		let old = locks(m);
		let new: Vec<Value> = all
			.iter()
			.filter(|g| match (a.mode.as_str(), l.contains(g)) {
				("lock", true) | ("only", true) => true,
				("unlock", true) | ("only", false) => false,
				("toggle", true) => !old.contains(g),
				_ => old.contains(g),
			})
			.map(|g| g.as_str().into())
			.collect();
		if !matches!(a.mode.as_str(), "lock" | "unlock" | "toggle" | "only") {
			bail!("mode: '{}' is not one of lock, unlock, toggle, only", a.mode);
		}
		let n = new.len();
		s.doc.meshes.get_mut(id).unwrap().props.insert(LOCKS.into(), Value::List(new));
		Ok(json!({ "locked": n }))
	})
	.menu("Weights/Locks")
	.poll(need_mesh);
	r.add::<Normalize, _, _>("weights.normalize_all", "Normalize All", "Make the weights of every vertex add up to one.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let mut w = all_or(s, o, id, &[], a.selected)?;
		if !a.groups.is_empty() {
			let l = choose(&m.group_names(), &a.groups)?;
			w = Work::new(s, id, w.names.iter().chain(l.iter().filter(|g| !w.names.contains(g))).cloned().collect(), a.selected)?;
			// the others stay, these fill what is left
			for (g, k) in w.names.iter().zip(&mut w.locked) {
				*k |= !l.contains(g);
			}
		}
		if a.lock_active {
			let g = active_group(s, o, m)?;
			w.names.iter().zip(&mut w.locked).for_each(|(n, k)| *k |= *n == g);
		}
		w.unlocked()?;
		let on = w.on();
		wt::normalize(&mut w.cols, &w.locked, &on);
		Ok(json!({ "groups": w.store(s) }))
	})
	.menu("Weights")
	.poll(need_mesh);
	r.add::<NormalizeGroup, _, _>("weights.normalize", "Normalize", "Scale groups so that their largest weight is one.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let mut w = Work::new(s, id, chosen(s, o, s.doc.meshes.get(id).unwrap(), &a.groups)?, false)?;
		w.unlocked()?;
		for (c, _) in w.cols.iter_mut().zip(&w.locked).filter(|c| !c.1) {
			let top = c.iter().copied().fold(0.0, f32::max);
			if top > 0.0 {
				c.iter_mut().for_each(|w| *w /= top);
			}
		}
		Ok(json!({ "groups": w.store(s) }))
	})
	.menu("Weights")
	.poll(need_mesh);
	r.add::<Limit, _, _>("weights.limit_total", "Limit Total", "Let no more than so many groups move a vertex; the weakest go.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let mut w = all_or(s, o, id, &a.groups, a.selected)?;
		w.unlocked()?;
		let on = w.on();
		let n = std::sync::atomic::AtomicUsize::new(0);
		let l = w.locked.clone();
		wt::rows(&mut w.cols, &on, |_, r| {
			let sum: f32 = r.iter().sum();
			let k = wt::limit_row(r, &l, a.limit.max(1));
			if k > 0 {
				n.fetch_add(k, std::sync::atomic::Ordering::Relaxed);
				if a.normalize {
					// back to the sum there was
					let now: f32 = r.iter().sum();
					if now > 0.0 && !l.iter().any(|l| *l) { r.iter_mut().for_each(|w| *w *= sum / now) } else { wt::normalize_row(r, &l) }
				}
			}
		});
		w.store(s);
		Ok(json!({ "removed": n.into_inner() }))
	})
	.menu("Weights")
	.poll(need_mesh);
	r.add::<Clean, _, _>("weights.clean", "Clean", "Take out weights that are too small to matter.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let mut w = all_or(s, o, id, &a.groups, a.selected)?;
		w.unlocked()?;
		let on = w.on();
		let n = std::sync::atomic::AtomicUsize::new(0);
		let l = w.locked.clone();
		wt::rows(&mut w.cols, &on, |_, r| {
			let top = r.iter().copied().fold(0.0, f32::max);
			let mut k = 0;
			let mut kept = !a.keep_single;
			for (w, l) in r.iter_mut().zip(&l) {
				if *w > 0.0 && *w <= a.limit && !l {
					if *w == top && !kept {
						kept = true;
						continue;
					}
					*w = 0.0;
					k += 1;
				}
			}
			n.fetch_add(k, std::sync::atomic::Ordering::Relaxed);
		});
		w.store(s);
		Ok(json!({ "removed": n.into_inner() }))
	})
	.menu("Weights")
	.poll(need_mesh);
	r.add::<Smooth, _, _>("weights.smooth", "Smooth", "Even out the weights of neighbouring vertices.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap().clone();
		let l = chosen(s, o, &m, &a.groups)?;
		// the rest of the bones only for the sum
		let more: Vec<String> = if a.normalize { bone_groups(s, o, &m) } else { Vec::new() };
		let sum = a.normalize && l.iter().all(|g| more.contains(g)) && moved_by(&s.doc, o).is_some();
		let k = l.len();
		let all: Vec<String> = if sum { l.iter().cloned().chain(more.into_iter().filter(|g| !l.contains(g))).collect() } else { l };
		let mut w = Work::new(s, id, all, a.selected)?;
		let on = w.on();
		let old: Vec<Option<Vec<f32>>> = w.cols[..k].iter().zip(&w.locked).map(|(c, l)| l.then(|| c.clone())).collect();
		wt::smooth(&m, &mut w.cols[..k], &on, a.factor.clamp(0.0, 1.0), a.repeat.clamp(1, 1000), a.expand.clamp(-1.0, 1.0));
		for (c, o) in w.cols.iter_mut().zip(old) {
			if let Some(o) = o {
				*c = o;
			}
		}
		if sum {
			wt::normalize(&mut w.cols, &w.locked, &on);
		}
		Ok(json!({ "groups": w.store(s) }))
	})
	.menu("Weights")
	.drag(Drag::Factor("factor"))
	.wheel("repeat")
	.poll(need_mesh);
	r.add::<Mirror, _, _>("weights.mirror", "Mirror", "Give one side of a mesh the weights of the other, left groups to right groups.", mirror).menu("Weights").poll(need_mesh);
	r.add::<Levels, _, _>("weights.levels", "Levels", "Multiply weights and add to them.", |s, a| formula(s, &a.object, &a.groups, a.selected, |w| w * a.gain + a.offset)).menu("Weights").drag(Drag::Factor("gain")).poll(need_mesh);
	r.add::<Levels, _, _>("weights.invert", "Invert", "One minus the weight.", |s, a| formula(s, &a.object, &a.groups, a.selected, |w| 1.0 - w)).menu("Weights").poll(need_mesh);
	r.add::<Quantize, _, _>("weights.quantize", "Quantize", "Round weights to steps.", |s, a| {
		let k = a.steps.max(1) as f32;
		formula(s, &a.object, &a.groups, a.selected, move |w| (w * k).round() / k)
	})
	.menu("Weights")
	.poll(need_mesh);
	r.add::<Transfer, _, _>("weights.transfer", "Transfer Weights", "Give other meshes the weights of the active one, by the place in the world: clothes follow the body.", transfer).menu("Weights").poll(need_mesh);
	r.add::<Gradient, _, _>("weights.gradient", "Weight Gradient", "Weights that go over from one point to another.", gradient).menu("Weights").poll(need_mesh);
	r.add::<Fill, _, _>("weights.set", "Set Weight", "Fill a group with one weight.", |s, a| formula(s, &a.object, &if a.group.is_empty() { vec![] } else { vec![a.group.clone()] }, a.selected, |_| a.weight)).keys(&["weight:Ctrl+X"]).menu("Weights").poll(need_mesh);
	r.add::<Paint, _, _>("weights.paint", "Paint Weights", "One brush stroke in weight paint mode.", paint).poll(need_mesh);
}
