//! Choosing vertices, edges and faces.
use super::{Elem, in_edit_mode, reselect, select_mode, some};
use crate::testing::Rng;
use crate::topo::{NIL, Topo};
use anyhow::{Result, anyhow, bail};
use glam::Vec3;
use r3d_core::{AttrData, Domain, NoParams, ReflectEnum, Registry, Session, attr};
use serde_json::{Value as Json, json};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// Order in which elements were picked, 0 = not picked one by one. The highest number is the active element.
pub const ORDER_VERT: &str = ".select_order_vert";
pub const ORDER_EDGE: &str = ".select_order_edge";
pub const ORDER_FACE: &str = ".select_order_face";

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pick {
	#[default]
	Set,
	Add,
	Remove,
	Toggle,
}

fn order(e: Elem) -> (&'static str, Domain) {
	match e {
		Elem::Vert => (ORDER_VERT, Domain::Vertex),
		Elem::Edge => (ORDER_EDGE, Domain::Edge),
		Elem::Face => (ORDER_FACE, Domain::Face),
	}
}
pub fn forget_order(t: &mut Topo) {
	for e in [Elem::Vert, Elem::Edge, Elem::Face] {
		let (n, d) = order(e);
		t.remove_attr(n, d);
	}
}
/// Selected elements that were picked one by one, first to last.
pub fn picked(t: &Topo, e: Elem) -> Vec<u32> {
	let (n, d) = order(e);
	let Some(AttrData::I32(b)) = t.attr_ref(n, d) else { return Vec::new() };
	let ok = |i: u32| match e {
		Elem::Vert => t.v_ok(i) && t.vsel[i as usize] != 0,
		Elem::Edge => t.e_ok(i) && t.esel[i as usize] != 0,
		Elem::Face => t.f_ok(i) && t.fsel[i as usize] != 0,
	};
	let mut l: Vec<(i32, u32)> = b.iter().enumerate().filter(|(i, o)| **o > 0 && ok(*i as u32)).map(|(i, o)| (*o, i as u32)).collect();
	l.sort_unstable();
	l.into_iter().map(|x| x.1).collect()
}
/// Where the last picked element is.
pub fn active_point(t: &Topo) -> Option<Vec3> {
	picked(t, Elem::Vert).last().map(|&v| t.co[v as usize]).or_else(|| picked(t, Elem::Edge).last().map(|&e| t.mid(e))).or_else(|| picked(t, Elem::Face).last().map(|&f| t.face_center(f)))
}

fn mask(sel: &mut [u8], hide: &[u8]) {
	sel.iter_mut().zip(hide).for_each(|(s, h)| *s &= (*h == 0) as u8);
}
/// Bring the three kinds of selection in line, starting from the one that is edited. Hidden elements are never selected.
pub fn flush(t: &mut Topo, mode: Elem) {
	mask(&mut t.vsel, &t.vhide);
	mask(&mut t.esel, &t.ehide);
	mask(&mut t.fsel, &t.fhide);
	match mode {
		Elem::Vert => t.select_from_verts(),
		Elem::Edge => {
			t.vsel.fill(0);
			for e in 0..t.ev.len() {
				if t.esel[e] != 0 && t.e_ok(e as u32) {
					t.ev[e].iter().for_each(|&v| t.vsel[v as usize] = 1);
				}
			}
			t.select_faces_from_edges();
		}
		Elem::Face => {
			t.vsel.fill(0);
			t.esel.fill(0);
			for f in t.sel_faces() {
				t.select_face(f);
			}
		}
	}
	mask(&mut t.esel, &t.ehide);
	mask(&mut t.fsel, &t.fhide);
}

/// Select, add or remove elements of one kind; they are turned into the kind being edited.
pub fn apply(t: &mut Topo, mode: Elem, how: Pick, kind: Elem, list: &[u32]) {
	let size = |e: Elem| t.len(order(e).1);
	let mut hit = vec![false; size(mode)];
	let mut given = vec![false; size(kind)];
	list.iter().for_each(|&i| given[i as usize] = true);
	match (mode, kind) {
		(Elem::Vert, Elem::Edge) => list.iter().for_each(|&e| t.ev[e as usize].iter().for_each(|&v| hit[v as usize] = true)),
		(Elem::Vert, Elem::Face) => list.iter().for_each(|&f| t.face_verts(f).iter().for_each(|&v| hit[v as usize] = true)),
		(Elem::Edge, Elem::Face) => list.iter().for_each(|&f| t.face_edges(f).iter().for_each(|&e| hit[e as usize] = true)),
		(Elem::Edge, Elem::Vert) => t.edges().for_each(|e| hit[e as usize] = t.ev[e as usize].iter().all(|&x| given[x as usize])),
		(Elem::Face, Elem::Vert) => t.faces().for_each(|f| hit[f as usize] = t.face_verts(f).iter().all(|&x| given[x as usize])),
		(Elem::Face, Elem::Edge) => t.faces().for_each(|f| hit[f as usize] = t.face_edges(f).iter().all(|&x| given[x as usize])),
		_ => hit = given,
	}
	let s = match mode {
		Elem::Vert => &mut t.vsel,
		Elem::Edge => &mut t.esel,
		Elem::Face => &mut t.fsel,
	};
	for (s, h) in s.iter_mut().zip(hit) {
		*s = match how {
			Pick::Set => h as u8,
			Pick::Add => *s | h as u8,
			Pick::Remove => *s & !h as u8,
			Pick::Toggle => *s ^ h as u8,
		};
	}
	flush(t, mode);
}

fn run(s: &mut Session, how: Pick, f: impl FnOnce(&Topo, Elem) -> Result<(Elem, Vec<u32>)>) -> Result<Json> {
	reselect(s, |t, c| {
		let mode = select_mode(&c.tools);
		let (kind, list) = f(t, mode)?;
		if how == Pick::Set {
			forget_order(t);
		}
		apply(t, mode, how, kind, &list);
		Ok(json!({ "found": list.len() }))
	})
}

params! {
	/// Elements by index
	struct ByIndex {
		/// Vertex indices
		verts: Vec<u32>,
		/// Edge indices
		edges: Vec<u32>,
		/// Face indices
		faces: Vec<u32>,
		/// set replaces the selection
		action: Pick,
	}
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
	#[default]
	Vert,
	Edge,
	Face,
}
params! {
	struct SelectMode {
		/// What is selected and shown
		mode: Kind,
		/// Add this kind to the ones already in use instead of switching
		extend: bool,
		/// Going from vertices to edges or faces, also take everything that touches the selection
		expand: bool,
	}
}
params! {
	struct Delimited {
		/// Start from these vertices instead of the selection
		verts: Vec<u32>,
		/// Start from these faces
		faces: Vec<u32>,
		/// Do not walk across: any of seam, sharp, material, uv, normal
		delimit: Vec<String>,
		/// set, add, remove or toggle
		action: Pick = Pick::Add,
	}
}
params! {
	struct Steps {
		/// How many times
		steps: u32 = 1,
	}
}
params! {
	struct FromEdge {
		/// Edge to start from; none = the selected edges
		edge: Option<u32>,
		/// set, add, remove or toggle
		action: Pick = Pick::Add,
	}
}
params! {
	struct Similar {
		/// vertices: normal, faces, edges, group. edges: length, direction, faces, angle, crease, bevel, seam, sharp. faces: material, area, sides, perimeter, normal, coplanar, smooth. Empty: the usual one of the mode
		kind: String,
		/// Largest difference: a share for sizes, an angle in radians for directions
		threshold: f32 = 0.01,
		/// equal, greater or less
		compare: String = "equal".into(),
	}
}
params! {
	struct Random {
		/// Share of the elements
		ratio: f32 = 0.5,
		/// Another number, another choice
		seed: u64,
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct Angle {
		/// Radians
		angle: f32 = std::f32::consts::FRAC_PI_6,
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct NonManifold {
		/// set, add, remove or toggle
		action: Pick,
		/// Edges without faces
		wire: bool = true,
		/// Edges with one face
		boundary: bool = true,
		/// Edges with three or more faces
		multi_face: bool = true,
		/// Edges whose faces look in opposite directions
		non_contiguous: bool = true,
		/// Vertices where separate fans of faces touch
		verts: bool = true,
	}
}
params! {
	struct Path {
		/// First element; none = the last one picked before
		from: Option<u32>,
		/// Last element; none = the last one picked
		to: Option<u32>,
		/// Count steps instead of measuring lengths
		steps: bool,
		/// Faces: take the whole rectangle between the two (needs a grid of quads)
		fill: bool,
		/// set, add, remove or toggle
		action: Pick = Pick::Add,
	}
}
params! {
	struct Sides {
		/// Number of corners
		sides: u32 = 4,
		/// equal, less, greater or not_equal
		compare: String = "equal".into(),
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct BoxArg {
		/// Lowest corner of the box, object space
		min: [f32; 3] = [-1e30; 3],
		/// Highest corner
		max: [f32; 3] = [1e30; 3],
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct Facing {
		/// Direction in object space
		direction: [f32; 3] = [0.0, 0.0, 1.0],
		/// Largest angle to it, radians
		angle: f32 = 0.1,
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct Checker {
		/// Leave out this many elements between the kept ones
		skip: u32 = 1,
		/// Keep this many in a row
		nth: u32 = 1,
		/// Shift the pattern
		offset: u32,
	}
}
params! {
	struct Slot {
		/// Material slot
		slot: i32,
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct Group {
		/// Vertex group; empty = the active one
		group: String,
		/// Smallest weight
		weight: f32 = 0.0001,
		/// set, add, remove or toggle
		action: Pick,
	}
}
params! {
	struct Mirror {
		/// x, y or z
		axis: String = "x".into(),
		/// Keep the present selection as well
		extend: bool,
	}
}
params! {
	struct Only {
		/// set, add, remove or toggle
		action: Pick,
	}
}

fn delimiter<'a>(t: &'a Topo, what: &[String]) -> Result<Box<dyn Fn(u32) -> bool + 'a>> {
	let mut l: Vec<Box<dyn Fn(u32) -> bool + 'a>> = Vec::new();
	for w in what {
		l.push(match w.as_str() {
			"seam" => Box::new(|e| t.bool(attr::SEAM, Domain::Edge, e)),
			"sharp" => Box::new(|e| t.bool(attr::SHARP_EDGE, Domain::Edge, e)),
			"material" => Box::new(|e| {
				let mut it = t.faces_of(e).map(|f| t.int(attr::MATERIAL, Domain::Face, f));
				it.next().is_some_and(|a| it.any(|b| a != b))
			}),
			"normal" => Box::new(|e| t.bend(e).is_some_and(|a| a.abs() > 1e-3)),
			"uv" => {
				let n = t.uv_names();
				Box::new(move |e| uv_split(t, e, n.first().map(String::as_str).unwrap_or("")))
			}
			x => bail!("cannot stop at '{x}'; use seam, sharp, material, uv or normal"),
		});
	}
	Ok(Box::new(move |e| l.iter().any(|f| f(e))))
}
/// The UVs on both sides of an edge are not the same.
pub fn uv_split(t: &Topo, e: u32, map: &str) -> bool {
	let Some((a, b)) = t.pair(e) else { return true };
	let (an, bn) = (t.next(a), t.next(b));
	let (b0, b1) = if t.cv[a as usize] == t.cv[b as usize] { (b, bn) } else { (bn, b) };
	!t.uv(map, a).abs_diff_eq(t.uv(map, b0), 1e-5) || !t.uv(map, an).abs_diff_eq(t.uv(map, b1), 1e-5)
}

#[derive(PartialEq)]
struct Dist(f32);
impl Eq for Dist {}
impl PartialOrd for Dist {
	fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
		Some(self.cmp(o))
	}
}
impl Ord for Dist {
	fn cmp(&self, o: &Self) -> std::cmp::Ordering {
		self.0.total_cmp(&o.0)
	}
}

/// Shortest way between two elements of a kind, both ends included. Lengths are measured between their middles.
pub fn shortest(t: &Topo, kind: Elem, from: u32, to: u32, steps: bool) -> Option<Vec<u32>> {
	let mut best = vec![(f32::MAX, NIL); t.len(order(kind).1)];
	let at = |i: u32| match kind {
		Elem::Vert => t.co[i as usize],
		Elem::Edge => t.mid(i),
		Elem::Face => t.face_center(i),
	};
	let mut heap = BinaryHeap::from([(Reverse(Dist(0.0)), from)]);
	best[from as usize].0 = 0.0;
	while let Some((Reverse(Dist(d)), i)) = heap.pop() {
		if i == to {
			break;
		}
		if d > best[i as usize].0 {
			continue;
		}
		let p = at(i);
		let mut go = |j: u32| {
			let w = d + if steps { 1.0 } else { at(j).distance(p) };
			if w < best[j as usize].0 {
				best[j as usize] = (w, i);
				heap.push((Reverse(Dist(w)), j));
			}
		};
		match kind {
			Elem::Vert => t.edges_of(i).filter(|&e| t.ehide[e as usize] == 0).for_each(|e| go(t.other(e, i))),
			Elem::Edge => t.ev[i as usize].iter().for_each(|&v| t.edges_of(v).filter(|&e| e != i && t.ehide[e as usize] == 0).for_each(&mut go)),
			Elem::Face => t.face_edges(i).iter().for_each(|&e| t.faces_of(e).filter(|&f| f != i && t.fhide[f as usize] == 0).for_each(&mut go)),
		}
	}
	if best[to as usize].0 == f32::MAX {
		return None;
	}
	let mut out = vec![to];
	let mut i = to;
	while i != from {
		i = best[i as usize].1;
		out.push(i);
	}
	out.reverse();
	Some(out)
}

/// Vertices where the faces do not form one fan.
fn pinched(t: &Topo, v: u32) -> bool {
	let c: Vec<u32> = t.corners_at(v).collect();
	if c.is_empty() {
		return false;
	}
	let mut seen = vec![c[0]];
	let mut i = 0;
	while i < seen.len() {
		for e in [t.ce[seen[i] as usize], t.ce[t.prev(seen[i]) as usize]] {
			for k in t.corners_of(e) {
				let o = if t.cv[k as usize] == v { k } else { t.next(k) };
				if !seen.contains(&o) {
					seen.push(o);
				}
			}
		}
		i += 1;
	}
	seen.len() != c.len()
}
/// Edges that no solid has: loose ones, borders, those with three faces or with faces that disagree about the outside.
pub fn bad_edges(t: &Topo, wire: bool, boundary: bool, multi: bool, flipped: bool) -> Vec<u32> {
	t.edges()
		.filter(|&e| match t.sides(e) {
			0 => wire,
			1 => boundary,
			2 => flipped && t.pair(e).is_some_and(|(a, b)| t.cv[a as usize] == t.cv[b as usize]),
			_ => multi,
		})
		.collect()
}

fn similar(t: &Topo, mode: Elem, kind: &str, th: f32, cmp: &str) -> Result<Vec<u32>> {
	let near = |a: f32, b: f32, slack: f32| match cmp {
		"greater" => a >= b - slack,
		"less" => a <= b + slack,
		_ => (a - b).abs() <= slack,
	};
	let all = all_of(t, mode);
	let sel = some_selected(t, mode)?;
	let value = |val: &dyn Fn(u32) -> f32, slack: &dyn Fn(f32) -> f32| -> Vec<u32> {
		let mut want: Vec<f32> = sel.iter().map(|&i| val(i)).collect();
		want.sort_by(f32::total_cmp);
		want.dedup();
		all.iter()
			.copied()
			.filter(|&i| {
				let x = val(i);
				want.iter().any(|&w| near(x, w, slack(w)))
			})
			.collect()
	};
	let dirs = |val: &dyn Fn(u32) -> Vec3, both: bool| -> Vec<u32> {
		let want: Vec<Vec3> = sel.iter().map(|&i| val(i)).collect();
		let c = th.cos();
		all.iter()
			.copied()
			.filter(|&i| {
				let x = val(i);
				want.iter().any(|w| if both { w.dot(x).abs() } else { w.dot(x) } >= c - 1e-6)
			})
			.collect()
	};
	let share = |w: f32| th * w.abs() + 1e-6;
	let same = |_: f32| th.clamp(1e-6, 0.4);
	let flat = |_: f32| th;
	let k = if kind.is_empty() { ["normal", "length", "area"][mode as usize] } else { kind };
	Ok(match (mode, k) {
		(Elem::Vert, "normal") => dirs(&|v| t.vert_normal(v), false),
		(Elem::Vert, "faces") => value(&|v| t.corners_at(v).count() as f32, &same),
		(Elem::Vert, "edges") => value(&|v| t.valence(v) as f32, &same),
		(Elem::Vert, "group") => {
			let g = format!("{}{}", attr::GROUP, t.mesh_header().active_group);
			value(&|v| t.float(&g, Domain::Vertex, v), &flat)
		}
		(Elem::Edge, "length") => value(&|e| edge_vec(t, e).length(), &share),
		(Elem::Edge, "direction") => dirs(&|e| edge_vec(t, e).normalize_or_zero(), true),
		(Elem::Edge, "faces") => value(&|e| t.sides(e) as f32, &same),
		(Elem::Edge, "angle") => value(&|e| t.bend(e).unwrap_or(9.0), &flat),
		(Elem::Edge, "crease") => value(&|e| t.float(attr::CREASE, Domain::Edge, e), &flat),
		(Elem::Edge, "bevel") => value(&|e| t.float(attr::BEVEL_EDGE, Domain::Edge, e), &flat),
		(Elem::Edge, "seam") => value(&|e| t.bool(attr::SEAM, Domain::Edge, e) as u8 as f32, &same),
		(Elem::Edge, "sharp") => value(&|e| t.bool(attr::SHARP_EDGE, Domain::Edge, e) as u8 as f32, &same),
		(Elem::Face, "material") => value(&|f| t.int(attr::MATERIAL, Domain::Face, f) as f32, &same),
		(Elem::Face, "area") => value(&|f| t.face_area(f), &share),
		(Elem::Face, "sides") => value(&|f| t.size(f) as f32, &same),
		(Elem::Face, "perimeter") => value(&|f| t.corners(f).map(|c| t.dir(c).length()).sum(), &share),
		(Elem::Face, "normal") => dirs(&|f| t.face_normal(f), false),
		(Elem::Face, "smooth") => value(&|f| t.bool(attr::SHARP_FACE, Domain::Face, f) as u8 as f32, &same),
		(Elem::Face, "coplanar") => {
			let near = dirs(&|f| t.face_normal(f), false);
			let w: Vec<(Vec3, f32)> = sel.iter().map(|&f| (t.face_normal(f), t.face_normal(f).dot(t.face_center(f)))).collect();
			near.into_iter().filter(|&f| w.iter().any(|(m, d)| (m.dot(t.face_center(f)) - d).abs() <= th.max(1e-4))).collect()
		}
		(m, x) => bail!("{} cannot be compared by '{x}'", ["vertices", "edges", "faces"][m as usize]),
	})
}
pub fn edge_vec(t: &Topo, e: u32) -> Vec3 {
	let [a, b] = t.ev[e as usize];
	t.co[b as usize] - t.co[a as usize]
}

fn all_of(t: &Topo, e: Elem) -> Vec<u32> {
	match e {
		Elem::Vert => t.verts().collect(),
		Elem::Edge => t.edges().collect(),
		Elem::Face => t.faces().collect(),
	}
}
pub fn selected(t: &Topo, e: Elem) -> Vec<u32> {
	match e {
		Elem::Vert => t.sel_verts(),
		Elem::Edge => t.sel_edges(),
		Elem::Face => t.sel_faces(),
	}
}
fn some_selected(t: &Topo, e: Elem) -> Result<Vec<u32>> {
	let l = selected(t, e);
	some(&l, ["vertex", "edge", "face"][e as usize])?;
	Ok(l)
}
fn start_edges(t: &Topo, e: Option<u32>) -> Result<Vec<u32>> {
	match e {
		Some(e) if !t.e_ok(e) => bail!("there is no edge {e}; the mesh has {}", t.ev.len()),
		Some(e) => Ok(vec![e]),
		None => some_selected(t, Elem::Edge),
	}
}

fn there(l: &[u32], n: usize, what: &str) -> Result<()> {
	match l.iter().find(|i| **i as usize >= n) {
		Some(i) => bail!("there is no {what} {i}; the mesh has {n}"),
		None => Ok(()),
	}
}
pub fn register(r: &mut Registry) {
	let m = "Select";
	r.add::<ByIndex, _, _>("mesh.select", "Select Elements", "Select vertices, edges and faces by index. The order of single picks is remembered for merge at first/last, the active pivot and shortest path.", |s, a| {
		reselect(s, |t, c| {
			let mode = select_mode(&c.tools);
			there(&a.verts, t.co.len(), "vertex")?;
			there(&a.edges, t.ev.len(), "edge")?;
			there(&a.faces, t.fsel.len(), "face")?;
			if a.action == Pick::Set {
				t.clear_selection();
				forget_order(t);
			}
			let how = if a.action == Pick::Set { Pick::Add } else { a.action };
			for (kind, list) in [(Elem::Vert, &a.verts), (Elem::Edge, &a.edges), (Elem::Face, &a.faces)] {
				if list.is_empty() {
					continue;
				}
				apply(t, mode, how, kind, list);
				let (n, d) = order(kind);
				if let AttrData::I32(b) = t.attr(n, d, AttrData::I32(Default::default())) {
					let b = b.make_mut();
					let last = b.iter().copied().max().unwrap_or(0);
					for (&i, k) in list.iter().zip(last + 1..) {
						b[i as usize] = if how == Pick::Remove { 0 } else { k };
					}
				}
			}
			Ok(Json::Null)
		})
	})
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.select_all", "All", "Select everything that is visible.", |s, _| run(s, Pick::Set, |t, e| Ok((e, all_of(t, e))))).keys(&["edit:A"]).menu(m).poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.select_none", "None", "Select nothing.", |s, _| run(s, Pick::Set, |_, e| Ok((e, Vec::new())))).keys(&["edit:Alt+A"]).menu(m).poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.select_invert", "Invert", "Select what is not selected.", |s, _| run(s, Pick::Toggle, |t, e| Ok((e, all_of(t, e))))).keys(&["edit:Ctrl+I"]).menu(m).poll(in_edit_mode);
	r.add::<SelectMode, _, _>("mesh.select_mode", "Select Mode", "Select vertices, edges or faces. The present selection is converted.", |s, a| set_mode(s, &a)).menu("Select/Mode").poll(in_edit_mode);
	for (id, label, key, mode) in [("mesh.vertex_mode", "Vertex Select", &["edit:1"], Kind::Vert), ("mesh.edge_mode", "Edge Select", &["edit:2"], Kind::Edge), ("mesh.face_mode", "Face Select", &["edit:3"], Kind::Face)] {
		r.add::<NoParams, _, _>(id, label, "Switch the kind of element that is selected.", move |s, _| set_mode(s, &SelectMode { mode, ..Default::default() })).keys(key).menu("Select/Mode").poll(in_edit_mode);
	}
	r.add::<Delimited, _, _>("mesh.select_linked", "Linked", "Select everything connected to the selection or to the given elements, stopping at seams, sharp edges or materials when wanted.", |s, a| {
		run(s, a.action, |t, _| {
			there(&a.verts, t.co.len(), "vertex")?;
			there(&a.faces, t.fsel.len(), "face")?;
			let mut from = a.faces.clone();
			let mut verts = a.verts.clone();
			if from.is_empty() && verts.is_empty() {
				from = t.sel_faces();
				verts = t.sel_verts();
			}
			if a.delimit.is_empty() {
				let mut seen = vec![false; t.co.len()];
				verts.extend(from.iter().flat_map(|&f| t.face_verts(f).to_vec()));
				let mut out: Vec<u32> = verts.into_iter().filter(|&v| !std::mem::replace(&mut seen[v as usize], true)).collect();
				let mut i = 0;
				while i < out.len() {
					for e in t.edges_of(out[i]) {
						let o = t.other(e, out[i]);
						if !std::mem::replace(&mut seen[o as usize], true) {
							out.push(o);
						}
					}
					i += 1;
				}
				return Ok((Elem::Vert, out));
			}
			let stop = delimiter(t, &a.delimit)?;
			if from.is_empty() {
				from.extend(verts.iter().filter_map(|&v| t.corners_at(v).map(|c| t.cf[c as usize]).next()));
			}
			let mut seen = vec![false; t.fsel.len()];
			let mut out = Vec::new();
			for f in from {
				if !seen[f as usize] {
					out.extend(t.flood(f, &mut seen, &stop));
				}
			}
			Ok((Elem::Face, out))
		})
	})
	.keys(&["edit:L", "edit:Ctrl+L"])
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Steps, _, _>("mesh.select_more", "More", "Grow the selection by one ring of neighbours.", |s, a| {
		reselect(s, |t, c| {
			let mode = select_mode(&c.tools);
			for _ in 0..a.steps {
				let faces_at = |v: u32| t.corners_at(v).map(|c| t.cf[c as usize]).collect::<Vec<_>>();
				let mut l: Vec<u32> = match mode {
					Elem::Vert => t.sel_verts().iter().flat_map(|&v| t.edges_of(v).map(|e| t.other(e, v)).chain(faces_at(v).into_iter().flat_map(|f| t.face_verts(f).to_vec())).collect::<Vec<_>>()).collect(),
					Elem::Edge => t.sel_edges().iter().flat_map(|&e| t.ev[e as usize].into_iter().flat_map(|v| t.edges_of(v).collect::<Vec<_>>()).collect::<Vec<_>>()).collect(),
					Elem::Face => t.sel_faces().iter().flat_map(|&f| t.face_verts(f).iter().flat_map(|&v| faces_at(v)).collect::<Vec<_>>()).collect(),
				};
				l.dedup();
				apply(t, mode, Pick::Add, mode, &l);
			}
			Ok(Json::Null)
		})
	})
	.keys(&["edit:Ctrl+NumpadAdd"])
	.menu("Select/More or Less")
	.poll(in_edit_mode);
	r.add::<Steps, _, _>("mesh.select_less", "Less", "Shrink the selection by one ring.", |s, a| {
		reselect(s, |t, c| {
			let mode = select_mode(&c.tools);
			for _ in 0..a.steps {
				let border = |v: u32| t.edges_of(v).any(|e| t.sides(e) == 1);
				let l: Vec<u32> = match mode {
					Elem::Vert => t.sel_verts().into_iter().filter(|&v| border(v) || t.edges_of(v).any(|e| t.vsel[t.other(e, v) as usize] == 0)).collect(),
					Elem::Edge => t.sel_edges().into_iter().filter(|&e| t.ev[e as usize].iter().any(|&v| t.edges_of(v).any(|x| t.esel[x as usize] == 0))).collect(),
					Elem::Face => t.sel_faces().into_iter().filter(|&f| t.face_verts(f).iter().any(|&v| border(v) || t.corners_at(v).any(|c| t.fsel[t.cf[c as usize] as usize] == 0))).collect(),
				};
				apply(t, mode, Pick::Remove, mode, &l);
			}
			Ok(Json::Null)
		})
	})
	.keys(&["edit:Ctrl+NumpadSubtract"])
	.menu("Select/More or Less")
	.poll(in_edit_mode);
	r.add::<FromEdge, _, _>("mesh.select_loop", "Edge Loops", "Select the edge loops of an edge or of the selected edges. In face mode: the face loop across the edge.", |s, a| {
		run(s, a.action, |t, mode| {
			let from = start_edges(t, a.edge)?;
			if mode == Elem::Face {
				let mut f: Vec<u32> = from.iter().flat_map(|&e| t.edge_ring(e).0).flat_map(|e| t.faces_of(e).filter(|&f| t.size(f) == 4).collect::<Vec<_>>()).collect();
				f.sort_unstable();
				f.dedup();
				return Ok((Elem::Face, f));
			}
			Ok((Elem::Edge, spread(t, from, |e| t.edge_loop(e))))
		})
	})
	.keys(&["edit:Alt+LeftMouse"])
	.menu("Select/Loops")
	.poll(in_edit_mode);
	r.add::<FromEdge, _, _>("mesh.select_ring", "Edge Rings", "Select the edges side by side across quads.", |s, a| run(s, a.action, |t, _| Ok((Elem::Edge, spread(t, start_edges(t, a.edge)?, |e| t.edge_ring(e).0)))))
		.keys(&["edit:Ctrl+Alt+LeftMouse"])
		.menu("Select/Loops")
		.poll(in_edit_mode);
	r.add::<Similar, _, _>("mesh.select_similar", "Similar", "Select elements that are like the selected ones.", |s, a| run(s, Pick::Add, |t, mode| Ok((mode, similar(t, mode, &a.kind, a.threshold, &a.compare)?)))).keys(&["edit:Shift+G"]).menu(m).poll(in_edit_mode);
	r.add::<Random, _, _>("mesh.select_random", "Random", "Select a random share of the elements.", |s, a| {
		run(s, a.action, |t, mode| {
			let mut r = Rng(a.seed.wrapping_mul(0x5851_f42d_4c95_7f2d));
			Ok((mode, all_of(t, mode).into_iter().filter(|_| r.f() < a.ratio).collect()))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Angle, _, _>("mesh.select_sharp", "Sharp Edges", "Select edges whose faces meet at more than an angle.", |s, a| run(s, a.action, |t, _| Ok((Elem::Edge, t.edges().filter(|&e| t.bend(e).is_some_and(|b| b.abs() > a.angle)).collect())))).menu(m).poll(in_edit_mode);
	r.add::<Angle, _, _>("mesh.select_flat", "Linked Flat Faces", "Grow the selected faces over neighbours that bend by less than an angle.", |s, a| {
		run(s, a.action, |t, _| {
			let mut seen = vec![false; t.fsel.len()];
			let stop = |e: u32| t.bend(e).is_none_or(|b| b.abs() > a.angle);
			let mut out = Vec::new();
			for f in some_selected(t, Elem::Face)? {
				if !seen[f as usize] {
					out.extend(t.flood(f, &mut seen, &stop));
				}
			}
			Ok((Elem::Face, out))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<NonManifold, _, _>("mesh.select_non_manifold", "Non Manifold", "Select what keeps the mesh from being a solid: open edges, loose edges, edges with three faces, pinched vertices.", |s, a| {
		run(s, a.action, |t, mode| {
			let e = bad_edges(t, a.wire, a.boundary, a.multi_face, a.non_contiguous);
			if mode != Elem::Vert {
				return Ok((Elem::Edge, e));
			}
			let mut v: Vec<u32> = e.iter().flat_map(|&e| t.ev[e as usize]).collect();
			if a.verts {
				v.extend(t.verts().filter(|&v| (a.wire && t.valence(v) == 0) || pinched(t, v)));
			}
			v.sort_unstable();
			v.dedup();
			Ok((Elem::Vert, v))
		})
	})
	.keys(&["edit:Shift+Ctrl+Alt+M"])
	.menu(m)
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.select_boundary", "Boundary Loop", "Select the outline of the selected faces.", |s, _| {
		let n = std::cell::Cell::new(0);
		reselect(s, |t, _| {
			let l: Vec<u32> = t.edges().filter(|&e| t.faces_of(e).filter(|&f| t.fsel[f as usize] != 0).count() == 1).collect();
			some(&l, "face")?;
			n.set(l.len());
			t.clear_selection();
			l.iter().for_each(|&e| t.select_edge(e));
			Ok(Json::Null)
		})?;
		let mut r = set_mode(s, &SelectMode { mode: Kind::Edge, ..Default::default() })?;
		r["found"] = json!(n.get());
		Ok(r)
	})
	.menu("Select/Loops")
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.select_inside", "Loop Inner Region", "Select the smaller region of faces that the selected edge loop encloses.", |s, _| {
		reselect(s, |t, _| {
			let on = t.esel.clone();
			let mut seen = vec![false; t.fsel.len()];
			let mut best: Option<Vec<u32>> = None;
			for e in t.sel_edges() {
				for f in t.faces_of(e) {
					if !seen[f as usize] {
						let r = t.flood(f, &mut seen, &|x| on[x as usize] != 0);
						if best.as_ref().is_none_or(|b| r.len() < b.len()) {
							best = Some(r);
						}
					}
				}
			}
			let Some(b) = best else { bail!("select a closed loop of edges") };
			t.clear_selection();
			b.iter().for_each(|&f| t.select_face(f));
			Ok(Json::Null)
		})?;
		set_mode(s, &SelectMode { mode: Kind::Face, ..Default::default() })
	})
	.menu("Select/Loops")
	.poll(in_edit_mode);
	r.add::<Only, _, _>("mesh.select_loose", "Loose Geometry", "Select vertices and edges without faces, and faces without neighbours.", |s, a| {
		run(s, a.action, |t, mode| {
			let l = match mode {
				Elem::Vert => t.verts().filter(|&v| t.edges_of(v).all(|e| t.sides(e) == 0)).collect(),
				Elem::Edge => t.edges().filter(|&e| t.sides(e) == 0).collect(),
				Elem::Face => t.faces().filter(|&f| t.face_edges(f).iter().all(|&e| t.sides(e) == 1)).collect(),
			};
			Ok((mode, l))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Only, _, _>("mesh.select_interior", "Interior Faces", "Select faces all of whose edges have three or more faces.", |s, a| run(s, a.action, |t, _| Ok((Elem::Face, t.faces().filter(|&f| t.face_edges(f).iter().all(|&e| t.sides(e) > 2)).collect())))).menu(m).poll(in_edit_mode);
	r.add::<Sides, _, _>("mesh.select_by_sides", "Faces by Sides", "Select triangles, quads or faces with any number of corners.", |s, a| {
		run(s, a.action, |t, _| {
			let n = a.sides as usize;
			let ok = |k: usize| match a.compare.as_str() {
				"less" => k < n,
				"greater" => k > n,
				"not_equal" => k != n,
				_ => k == n,
			};
			Ok((Elem::Face, t.faces().filter(|&f| ok(t.size(f))).collect()))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<BoxArg, _, _>("mesh.select_box", "In Box", "Select the elements whose vertices all lie in a box in object space.", |s, a| {
		run(s, a.action, |t, _| {
			let (lo, hi) = (Vec3::from(a.min), Vec3::from(a.max));
			let v = t.verts().filter(|&v| t.co[v as usize].cmpge(lo).all() && t.co[v as usize].cmple(hi).all()).collect();
			Ok((Elem::Vert, v))
		})
	})
	.poll(in_edit_mode);
	r.add::<Facing, _, _>("mesh.select_facing", "Facing", "Select faces that look in a direction.", |s, a| {
		run(s, a.action, |t, _| {
			let (d, c) = (Vec3::from(a.direction).normalize_or(Vec3::Z), a.angle.cos());
			Ok((Elem::Face, t.faces().filter(|&f| t.face_normal(f).dot(d) >= c - 1e-6).collect()))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Path, _, _>("mesh.select_path", "Shortest Path", "Select the shortest way between two elements: the last two picked, or the given ones.", |s, a| {
		run(s, a.action, |t, mode| {
			let mut p = picked(t, mode);
			if p.len() < 2 && a.to.is_none() {
				p = selected(t, mode);
			}
			let to = a.to.or(p.last().copied());
			let from = a.from.or(if a.to.is_some() { p.last().copied() } else { p.iter().rev().nth(1).copied() });
			let (Some(from), Some(to)) = (from, to) else { bail!("pick two elements, or give from and to") };
			let n = t.len(order(mode).1) as u32;
			if from.max(to) >= n {
				bail!("there is no element {}; the mesh has {n}", from.max(to));
			}
			if a.fill && mode == Elem::Face {
				return Ok((mode, rectangle(t, from, to)?));
			}
			let l = shortest(t, mode, from, to, a.steps).ok_or_else(|| anyhow!("the two are not connected"))?;
			Ok((mode, l))
		})
	})
	.keys(&["edit:Ctrl+LeftMouse"])
	.menu("Select/Linked")
	.poll(in_edit_mode);
	r.add::<Checker, _, _>("mesh.select_checker", "Checker Deselect", "Take every other element of loops and strips out of the selection.", |s, a| {
		reselect(s, |t, c| {
			let mode = select_mode(&c.tools);
			let l = some_selected(t, mode)?;
			let depth = steps_from(t, mode, picked(t, mode).last().copied().unwrap_or(l[0]), &l);
			let period = (a.skip + a.nth).max(1);
			let out: Vec<u32> = l.into_iter().filter(|i| (depth[i] + a.offset) % period >= a.nth.max(1)).collect();
			apply(t, mode, Pick::Remove, mode, &out);
			Ok(json!({ "deselected": out.len() }))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Slot, _, _>("mesh.select_material", "By Material", "Select the faces of a material slot.", |s, a| run(s, a.action, |t, _| Ok((Elem::Face, t.faces().filter(|&f| t.int(attr::MATERIAL, Domain::Face, f) == a.slot).collect())))).menu(m).poll(in_edit_mode);
	r.add::<Group, _, _>("mesh.select_group", "By Vertex Group", "Select the vertices of a vertex group.", |s, a| {
		run(s, a.action, |t, _| {
			let g = if a.group.is_empty() { t.mesh_header().active_group.clone() } else { a.group.clone() };
			let n = format!("{}{g}", attr::GROUP);
			if t.attr_ref(&n, Domain::Vertex).is_none() {
				bail!("the mesh has no vertex group '{g}'");
			}
			Ok((Elem::Vert, t.verts().filter(|&v| t.float(&n, Domain::Vertex, v) >= a.weight).collect()))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Mirror, _, _>("mesh.select_mirror", "Mirror Selection", "Select the vertices on the other side.", |s, a| {
		run(s, if a.extend { Pick::Add } else { Pick::Set }, |t, _| {
			let map = mirror_map(t, super::attrs::axis(&a.axis)?);
			Ok((Elem::Vert, t.sel_verts().iter().map(|&v| map[v as usize]).filter(|&v| v != NIL).collect()))
		})
	})
	.keys(&["edit:Shift+Ctrl+M"])
	.menu(m)
	.poll(in_edit_mode);
}
/// Vertex at the mirrored place of every vertex, or NIL.
pub fn mirror_map(t: &Topo, axis: usize) -> Vec<u32> {
	let tree = crate::bvh::Points::new(&t.co);
	let tol = tree.size() * 1e-4 + 1e-6;
	(0..t.co.len()).map(|v| {
		let mut p = t.co[v];
		p[axis] = -p[axis];
		tree.nearest(p, tol).map_or(NIL, |i| i.0)
	}).collect()
}

fn spread(t: &Topo, from: Vec<u32>, f: impl Fn(u32) -> Vec<u32>) -> Vec<u32> {
	let mut seen = vec![false; t.ev.len()];
	let mut out = Vec::new();
	for e in from {
		if !seen[e as usize] {
			for x in f(e) {
				if !std::mem::replace(&mut seen[x as usize], true) {
					out.push(x);
				}
			}
		}
	}
	out
}

/// Steps of every selected element from the start, walking only over selected ones.
fn steps_from(t: &Topo, mode: Elem, start: u32, l: &[u32]) -> rustc_hash::FxHashMap<u32, u32> {
	let on: rustc_hash::FxHashSet<u32> = l.iter().copied().collect();
	let mut depth = rustc_hash::FxHashMap::default();
	let mut queue = std::collections::VecDeque::new();
	for &x in std::iter::once(&start).chain(l) {
		if depth.contains_key(&x) {
			continue;
		}
		depth.insert(x, 0u32);
		queue.push_back(x);
		while let Some(i) = queue.pop_front() {
			let d = depth[&i] + 1;
			let near: Vec<u32> = match mode {
				Elem::Vert => t.edges_of(i).map(|e| t.other(e, i)).collect(),
				Elem::Edge => {
					// side by side in a ring counts before end to end in a loop
					let ring: Vec<u32> = t.corners_of(i).filter_map(|c| t.across(c)).map(|c| t.ce[c as usize]).filter(|e| on.contains(e)).collect();
					if ring.is_empty() { t.ev[i as usize].iter().flat_map(|&v| t.edges_of(v).collect::<Vec<_>>()).collect() } else { ring }
				}
				Elem::Face => t.face_edges(i).iter().flat_map(|&e| t.faces_of(e).collect::<Vec<_>>()).collect(),
			};
			for n in near {
				if on.contains(&n) && !depth.contains_key(&n) {
					depth.insert(n, d);
					queue.push_back(n);
				}
			}
		}
	}
	depth
}

fn set_mode(s: &mut Session, a: &SelectMode) -> Result<Json> {
	let old = s.doc.active_scene().tools.clone();
	let mut new = old.clone();
	{
		let l = [&mut new.select_vert, &mut new.select_edge, &mut new.select_face];
		let k = a.mode as usize;
		let on = l.iter().filter(|x| ***x).count();
		for (i, x) in l.into_iter().enumerate() {
			*x = if !a.extend { i == k } else if i == k { !*x || on == 1 } else { *x };
		}
	}
	let (from, to) = (select_mode(&old), select_mode(&new));
	if new != old {
		s.doc.active_scene_mut().tools = new;
	}
	reselect(s, |t, _| {
		if a.expand && from == Elem::Vert && to != Elem::Vert {
			for v in t.sel_verts() {
				if to == Elem::Edge {
					t.edges_of(v).collect::<Vec<_>>().into_iter().for_each(|e| t.esel[e as usize] = 1);
				} else {
					t.corners_at(v).collect::<Vec<_>>().into_iter().for_each(|c| t.fsel[t.cf[c as usize] as usize] = 1);
				}
			}
		} else if a.expand && from == Elem::Edge && to == Elem::Face {
			for e in t.sel_edges() {
				t.faces_of(e).collect::<Vec<_>>().into_iter().for_each(|f| t.fsel[f as usize] = 1);
			}
		}
		flush(t, to);
		Ok(json!({ "mode": a.mode.as_str() }))
	})
}

/// Faces of a rectangle between two corners of a grid of quads.
fn rectangle(t: &Topo, a: u32, b: u32) -> Result<Vec<u32>> {
	// faces met when walking straight on over quads, each with the corner to leave it by
	let line = |c: u32| {
		let mut out = Vec::new();
		let mut c = c;
		let start = t.cf[c as usize];
		while let Some((p, q)) = t.pair(t.ce[c as usize]) {
			let n = if p == c { q } else { p };
			let f = t.cf[n as usize];
			if t.size(f) != 4 || f == start || out.len() > t.fsel.len() {
				break;
			}
			c = t.next(t.next(n));
			out.push((f, c));
		}
		out
	};
	if t.size(a) != 4 || t.size(b) != 4 {
		bail!("both ends must be quads");
	}
	let mut best: Option<Vec<u32>> = None;
	for c in t.corners(a) {
		let mut row = vec![(a, c)];
		row.extend(line(c));
		for (i, &(f, k)) in row.iter().enumerate() {
			for left in [true, false] {
				let turn = |k: u32| if left { t.next(k) } else { t.prev(k) };
				let Some(j) = (if f == b { Some(0) } else { line(turn(k)).iter().position(|x| x.0 == b).map(|j| j + 1) }) else { continue };
				if best.as_ref().is_some_and(|b| b.len() <= (i + 1) * (j + 1)) {
					continue;
				}
				let mut out: Vec<u32> = Vec::new();
				for &(f, k) in &row[..=i] {
					out.push(f);
					out.extend(line(turn(k)).iter().take(j).map(|x| x.0));
				}
				out.sort_unstable();
				out.dedup();
				best = Some(out);
			}
		}
	}
	best.ok_or_else(|| anyhow!("the two faces do not lie on one grid"))
}
