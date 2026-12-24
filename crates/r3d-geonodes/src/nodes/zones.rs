//! Parts of a graph that run many times: repeat, for each element, and simulation, whose state goes from frame to frame.
use super::attributes::{item_list, item_sockets};
use super::*;
use parking_lot::Mutex;
use r3d_core::{Domain, Value};
use r3d_nodes::field::{Col, items, partner, picked};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::sync::LazyLock;

fn zone_prop() -> PropDef {
	PropDef::new("zone", "zone 1").desc("Both ends of a zone have the same name here")
}
/// Sockets of one end: its own and those listed in the settings of the output end.
fn zone_sockets(_: &Document, t: &NodeTree, n: &Node) -> Sockets {
	let d = defs::def(DefKind::Node, &n.kind).unwrap();
	let last = n.kind.replace("_input", "_output");
	let end = if n.kind == last { Some(n) } else { partner(t, n, &last) };
	let list = |s: &str| end.map(|e| item_sockets(&settings(e, s))).unwrap_or_default();
	let put = |parts: [Vec<S>; 3]| parts.into_iter().flatten().collect();
	let (i, o) = (d.inputs.clone(), d.outputs.clone());
	match n.kind.as_str() {
		"for_each_input" => Sockets { inputs: put([i, list("inputs"), vec![]]), outputs: put([o, list("inputs"), vec![]]) },
		"for_each_output" => {
			let main: Vec<S> = o[..1].iter().cloned().chain(list("items")).collect();
			Sockets { inputs: put([list("items"), i, list("generated")]), outputs: put([main, o[1..].to_vec(), list("generated")]) }
		}
		_ => Sockets { inputs: put([i, list("items"), vec![]]), outputs: put([o, list("items"), vec![]]) },
	}
}
fn settings(n: &Node, name: &str) -> Value {
	defs::def(DefKind::Node, &n.kind).map(|d| d.get(&n.params, name)).unwrap_or_default()
}
type Items = Vec<(String, K)>;
fn values(r: &mut Run, n: &Node, l: &Items) -> Result<FxHashMap<String, Val>> {
	l.iter()
		.map(|(name, k)| {
			let v = r.input(n, name)?;
			Ok((name.clone(), match (v, Kind::of(*k)) {
				(Val::Field(f), Some(k)) => f.to(k).into(),
				(v, _) => v,
			}))
		})
		.collect()
}
fn give(r: &mut Run, n: &Node, l: &Items, mut v: FxHashMap<String, Val>) {
	for (name, _) in l {
		r.out(n, name, v.remove(name).unwrap_or_default());
	}
}
/// Names that only nodes know, in all geometries of a round.
fn hidden(v: &FxHashMap<String, Val>) -> FxHashSet<String> {
	let mut o = FxHashSet::default();
	for g in v.values().filter_map(geo_of) {
		g.deep(&mut |g| {
			let mut add = |k: &String| {
				if k.starts_with('@') {
					o.insert(k.clone());
				}
			};
			g.mesh.iter().for_each(|m| m.attrs.keys().for_each(&mut add));
			g.curves.iter().for_each(|m| m.point.keys().chain(m.curve.keys()).for_each(&mut add));
			g.points.iter().for_each(|m| m.attrs.keys().for_each(&mut add));
			g.inst.iter().for_each(|m| m.attrs.keys().for_each(&mut add));
			g.clone()
		});
	}
	o
}
/// What a round caught for itself would pile up, so it goes when the round is over.
fn sweep(v: &mut FxHashMap<String, Val>, keep: &FxHashSet<String>) {
	for v in v.values_mut() {
		if let Some(g) = geo_of(v) {
			*v = val_of(g.strip(&|k| k.starts_with('@') && !keep.contains(k)));
		}
	}
}

// ---- simulation
/// Which modifier a graph runs in, so that its simulations have a place of their own.
#[derive(Clone, Copy, Default)]
pub struct Place {
	pub slot: u64,
	/// changes with everything that makes an old state useless
	pub sign: u64,
}
#[derive(Default)]
struct Chain {
	sign: u64,
	frames: BTreeMap<i64, (Arc<FxHashMap<String, Val>>, usize)>,
	used: u64,
}
#[derive(Default)]
struct Store {
	chains: FxHashMap<(u64, u64, bool), Chain>,
	clock: u64,
}
static STATES: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);
/// Most memory simulation states may take, in bytes.
pub static LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(2 << 30);
/// Forget all simulated frames.
pub fn clear() {
	STATES.lock().chains.clear();
}
/// Simulated frames that are kept, and the memory they take.
pub fn stored() -> (usize, usize) {
	let s = STATES.lock();
	s.chains.values().flat_map(|c| c.frames.values()).fold((0, 0), |(n, b), f| (n + 1, b + f.1))
}
fn weight(g: &Geo) -> usize {
	let c = g.element_counts();
	let attrs = g.mesh.as_ref().map_or(0, |m| m.attrs.len()) + 3;
	c.iter().sum::<usize>() * 8 * attrs + g.volume.as_ref().map_or(0, |v| v.grids.values().map(|g| g.data.len() * 4).sum())
}
impl Store {
	/// Nearest state at or before a frame.
	fn before(&mut self, k: (u64, u64, bool), sign: u64, f: i64) -> Option<(i64, Arc<FxHashMap<String, Val>>)> {
		self.clock += 1;
		let c = self.chains.entry(k).or_default();
		if c.sign != sign {
			*c = Chain { sign, ..Default::default() };
		}
		c.used = self.clock;
		c.frames.range(..=f).next_back().map(|(f, v)| (*f, v.0.clone()))
	}
	fn keep(&mut self, k: (u64, u64, bool), sign: u64, f: i64, v: Arc<FxHashMap<String, Val>>) {
		let size = v.values().filter_map(geo_of).map(|g| weight(&g)).sum::<usize>() + 256;
		let c = self.chains.entry(k).or_default();
		if c.sign != sign {
			return;
		}
		c.frames.insert(f, (v, size));
		let limit = LIMIT.load(std::sync::atomic::Ordering::Relaxed);
		let mut total: usize = self.chains.values().flat_map(|c| c.frames.values()).map(|f| f.1).sum();
		while total > limit {
			// oldest frame of the simulation that was used longest ago; the newest frame of each stays
			let Some((c, f)) = self.chains.values_mut().filter(|c| c.frames.len() > 1).min_by_key(|c| c.used).and_then(|c| c.frames.keys().next().copied().map(|f| (c, f))) else { break };
			total -= c.frames.remove(&f).map_or(0, |f| f.1);
		}
	}
}
/// A state outlives the run, so fields become attributes of the geometry in front of them, or single values.
fn settle(l: &Items, v: &mut FxHashMap<String, Val>, head: &str) {
	let mut at: Option<String> = None;
	for (name, _) in l {
		match v.get(name).cloned() {
			Some(Val::Ext(_)) => at = Some(name.clone()),
			Some(Val::Field(f)) if f.fixed().is_none() => {
				let key = format!("{head}{name}");
				let new = at.as_ref().and_then(|a| v.get(a)).and_then(geo_of).map(|g| {
					let mut o = g.clone();
					for p in g.places(Dom::Point).into_iter().chain(g.places(Dom::Instance)) {
						let c = evaluate(&p, &[&f]).pop().unwrap().col(r3d_nodes::field::Space::len(&p));
						o = o.store(p.on, &key, c);
					}
					o
				});
				if let (Some(a), Some(g)) = (&at, new) {
					v.insert(a.clone(), val_of(g));
				}
				v.insert(name.clone(), attribute(f.kind(), &key).into());
			}
			_ => {}
		}
	}
}
/// What comes in goes out, as it would come from a file.
pub(super) fn bake(r: &mut Run, n: &Node) -> Result<()> {
	let mut l: Items = vec![("Geometry".into(), K::Geometry)];
	l.extend(items(&r.param(n, "items")));
	let mut v = values(r, n, &l)?;
	settle(&l, &mut v, &format!("{}.", secret(r, n, "bake")));
	give(r, n, &l, v);
	Ok(())
}
fn simulate(r: &mut Run, n: &Node) -> Result<()> {
	let l = items(&r.param(n, "items"));
	let inp = r.partner(n, "simulation_input")?;
	let s = r.doc.active_scene();
	let (start, fps) = (s.frame_start as i64, s.fps.max(0.01));
	let now = r.host.time().floor() as i64;
	let place = r.host.any().downcast_ref::<Place>().copied().unwrap_or_default();
	let key = (hash((place.slot, r.host.object().idx)), hash((r.path(), n.id)), r.host.render());
	if now < start {
		let v = values(r, inp, &l)?;
		give(r, n, &l, v);
		return Ok(());
	}
	let found = STATES.lock().before(key, place.sign, now);
	let (mut at, mut state) = match found {
		Some((f, v)) if f == now => {
			give(r, n, &l, (*v).clone());
			return Ok(());
		}
		Some((f, v)) => (f + 1, (*v).clone()),
		None => (start, values(r, inp, &l)?),
	};
	while at <= now {
		let mut keep = hidden(&state);
		let mut v = state.clone();
		v.insert("Delta Time".into(), (if at == start { 0.0 } else { 1.0 / fps as f32 }).into());
		let next = r.zone(inp, at as u64, v, |r| if r.one::<bool>(n, "Skip")? { Ok(None) } else { values(r, n, &l).map(Some) })?;
		if let Some(x) = next {
			state = x;
			settle(&l, &mut state, "@state.");
			keep.extend(l.iter().map(|x| format!("@state.{}", x.0)));
			sweep(&mut state, &keep);
		}
		STATES.lock().keep(key, place.sign, at, Arc::new(state.clone()));
		at += 1;
	}
	give(r, n, &l, state);
	Ok(())
}

// ---- for each
/// One element as a geometry of its own.
fn element(g: &Geo, at: &At, i: u32) -> Geo {
	let one = |f: &dyn Fn(&mut Geo)| {
		let mut o = Geo { name: g.name.clone(), ..Default::default() };
		f(&mut o);
		o
	};
	match at.on {
		On::Mesh(d) => {
			let m = g.mesh.as_ref().unwrap();
			one(&|o| o.mesh = Some(Arc::new(part(m, d, i).into())))
		}
		On::Point => one(&|o| {
			let c = g.curves.as_ref().unwrap();
			o.points = Some(Arc::new(Points { positions: vec![c.positions[i as usize]].into(), attrs: gather_attrs(&c.point, &[i]), materials: c.materials.clone(), ..Default::default() }));
		}),
		On::Spline => one(&|o| o.curves = Some(Arc::new(g.curves.as_ref().unwrap().gather(&[i])))),
		On::Cloud => one(&|o| o.points = Some(Arc::new(g.points.as_ref().unwrap().gather(&[i])))),
		On::Instance => one(&|o| o.inst = Some(Arc::new(g.inst.as_ref().unwrap().gather(&[i])))),
	}
}
/// One element of a mesh without walking the whole mesh.
fn part(m: &Shape, d: Domain, i: u32) -> r3d_core::Mesh {
	use r3d_core::{Attribute, Mesh};
	let (v, corners, edges): (Vec<u32>, Vec<u32>, Vec<u32>) = match d {
		Domain::Vertex => (vec![i], Vec::new(), Vec::new()),
		Domain::Edge => (m.edges[i as usize].to_vec(), Vec::new(), vec![i]),
		_ => {
			let f = if d == Domain::Corner { m.corner_face()[i as usize] } else { i } as usize;
			(m.face_verts(f).to_vec(), m.face_range(f).map(|c| c as u32).collect(), m.face_range(f).map(|c| m.corner_edges[c]).collect())
		}
	};
	let n = v.len() as u32;
	let mut o = Mesh { name: m.name.clone(), materials: m.mesh.materials.clone(), active_uv: m.active_uv.clone(), positions: v.iter().map(|v| m.positions[*v as usize]).collect(), ..Default::default() };
	let mut face = None;
	if !corners.is_empty() {
		o.edges = (0..n).map(|k| [k, (k + 1) % n]).collect();
		o.corner_verts = (0..n).collect();
		o.corner_edges = (0..n).collect();
		o.face_offsets = vec![0, n].into();
		face = Some(m.corner_face()[corners[0] as usize]);
	} else if !edges.is_empty() {
		o.edges = vec![[0, 1]].into();
	}
	for (k, a) in &m.attrs {
		let data = match a.domain {
			Domain::Vertex => gather_data(&a.data, &v),
			Domain::Edge if !edges.is_empty() => gather_data(&a.data, &edges),
			Domain::Corner if !corners.is_empty() => gather_data(&a.data, &corners),
			Domain::Face if face.is_some() => gather_data(&a.data, &[face.unwrap()]),
			_ => continue,
		};
		o.attrs.insert(k.clone(), Attribute { domain: a.domain, data });
	}
	o
}
fn each(r: &mut Run, n: &Node) -> Result<()> {
	let inp = r.partner(n, "for_each_input")?;
	let (given, main, made) = (items(&r.param(n, "inputs")), items(&r.param(n, "items")), items(&r.param(n, "generated")));
	let g = geo(r, inp, "Geometry")?;
	let s = r.field(inp, "Selection", Kind::Bool)?;
	let d = dom(r, n);
	let want = r.used(inp, "Element");
	let mut fields = Vec::new();
	let mut fixed: FxHashMap<String, Val> = FxHashMap::default();
	for (name, k) in &given {
		match (Kind::of(*k), r.input(inp, name)?) {
			(Some(k), Val::Field(f)) => fields.push((name.clone(), f.to(k))),
			(_, v) => {
				fixed.insert(name.clone(), v);
			}
		}
	}
	let mut out = g.clone();
	let mut parts: Vec<Geo> = Vec::new();
	let mut round = 0u64;
	let keys: Vec<String> = made.iter().map(|m| secret(r, n, &format!("new {}", m.0))).collect();
	for at in g.places(d) {
		let l = picked(&at, &s);
		limit(l.len() as f64, 1e6, "elements to go through one by one")?;
		let v = evaluate(&at, &fields.iter().map(|f| &f.1).collect::<Vec<_>>());
		let mut results: Vec<Vec<Cell>> = vec![Vec::with_capacity(l.len()); main.len()];
		for (count, i) in l.iter().enumerate() {
			let mut z = fixed.clone();
			z.insert("Index".into(), (count as i32).into());
			if want {
				z.insert("Element".into(), val_of(element(&g, &at, *i)));
			}
			for (f, v) in fields.iter().zip(&v) {
				z.insert(f.0.clone(), Field::one(v.get(*i as usize)).into());
			}
			round += 1;
			let (row, geo) = r.zone(inp, round, z, |r| {
				let mut row = Vec::new();
				for (name, k) in &main {
					let k = Kind::of(*k).unwrap_or_default();
					let f = r.field(n, name, k)?;
					row.push(evaluate(&r3d_nodes::field::Nothing(1), &[&f])[0].get(0));
				}
				let mut g = if r.linked(n, "Geometry") { geo(r, n, "Geometry")? } else { Geo::default() };
				for ((name, k), key) in made.iter().zip(&keys) {
					let f = r.field(n, name, Kind::of(*k).unwrap_or_default())?;
					for p in g.places(Dom::Point).into_iter().chain(g.places(Dom::Instance)) {
						let c = evaluate(&p, &[&f]).pop().unwrap().col(r3d_nodes::field::Space::len(&p));
						g = g.store(p.on, key, c);
					}
				}
				Ok((row, g))
			})?;
			for (c, v) in results.iter_mut().zip(row) {
				c.push(v);
			}
			if !geo.is_empty() {
				parts.push(geo);
			}
		}
		// results go back to the elements they were made for
		for ((name, k), v) in main.iter().zip(results) {
			let k = Kind::of(*k).unwrap_or_default();
			let mut c = vec![Cell::zero(k); r3d_nodes::field::Space::len(&at)];
			l.iter().zip(v).for_each(|(i, v)| c[*i as usize] = v);
			out = out.store(at.on, &secret(r, n, name), column(k, &c));
		}
	}
	put(r, n, "Generated Geometry", if parts.is_empty() { Geo::default() } else { join(&parts) });
	put(r, n, "Geometry", out);
	for (name, k) in &main {
		let a = attribute(Kind::of(*k).unwrap_or_default(), &secret(r, n, name));
		r.out(n, name, a);
	}
	for ((name, k), key) in made.iter().zip(&keys) {
		r.out(n, name, attribute(Kind::of(*k).unwrap_or_default(), key));
	}
	Ok(())
}
fn column(k: Kind, c: &[Cell]) -> Col {
	macro_rules! go {
		($($n:ident),*) => { match k { $(Kind::$n => Col::$n(c.iter().map(|c| if let Cell::$n(v) = c { *v } else { Default::default() }).collect::<Vec<_>>().into())),* } };
	}
	go!(Float, Int, Bool, Vec, Color, Rot, Mat)
}

pub(super) fn init() {
	for k in ["repeat", "simulation", "for_each"] {
		graph::register_dynamic(&format!("{k}_input"), zone_sockets);
		graph::register_dynamic(&format!("{k}_output"), zone_sockets);
	}
	// ---- repeat
	reg(
		node("repeat_input", "Repeat Input", "zone").desc("Runs what lies between it and Repeat Output many times").props([zone_prop()]).inputs([S::int("Iterations", 1).min(0.0)]).outputs([S::plain("Iteration", K::Int)]),
		|r, n| outside(r, n, "repeat_output"),
	);
	reg(
		node("repeat_output", "Repeat Output", "zone").props([zone_prop(), PropDef::new("items", item_list(&[("Geometry", "geometry")])).desc("What goes from round to round: [[name, kind], ...]")]),
		|r, n| {
			let l = items(&r.param(n, "items"));
			let inp = r.partner(n, "repeat_input")?;
			let count = r.one::<i32>(inp, "Iterations")?;
			limit(count as f64, 1e7, "rounds")?;
			let mut v = values(r, inp, &l)?;
			for i in 0..count {
				let before = hidden(&v);
				let mut z = v;
				z.insert("Iteration".into(), i.into());
				v = r.zone(inp, i as u64, z, |r| values(r, n, &l))?;
				// a field may still need what the round has caught
				if v.values().all(|v| !matches!(v, Val::Field(f) if f.fixed().is_none())) {
					sweep(&mut v, &before);
				}
			}
			give(r, n, &l, v);
			Ok(())
		},
	);
	// ---- simulation
	reg(node("simulation_input", "Simulation Input", "zone").desc("Runs what lies between it and Simulation Output once per frame, each time on the result of the last").props([zone_prop()]).outputs([S::plain("Delta Time", K::Float)]), |r, n| {
		outside(r, n, "simulation_output")
	});
	reg(
		node("simulation_output", "Simulation Output", "zone")
			.props([zone_prop(), PropDef::new("items", item_list(&[("Geometry", "geometry")])).desc("State of the simulation: [[name, kind], ...]")])
			.inputs([S::bool("Skip", false).desc("Keep the last state as it is")]),
		simulate,
	);
	// ---- for each element
	reg(
		node("for_each_input", "For Each Element Input", "zone")
			.desc("Runs what lies between it and its other end for every element on its own")
			.props([zone_prop()])
			.inputs([geo_in("Geometry"), selection()])
			.outputs([S::plain("Index", K::Int), geo_in("Element").desc("The element alone")]),
		|r, n| outside(r, n, "for_each_output"),
	);
	reg(
		node("for_each_output", "For Each Element Output", "zone")
			.props([
				zone_prop(),
				domains("point", &[]),
				PropDef::new("inputs", Value::List(Vec::new())).desc("Fields that come in as one value per element: [[name, kind], ...]"),
				PropDef::new("items", Value::List(Vec::new())).desc("Values that go back to the elements: [[name, kind], ...]"),
				PropDef::new("generated", Value::List(Vec::new())).desc("Fields of the new geometry: [[name, kind], ...]"),
			])
			.inputs([geo_in("Geometry").desc("New geometry; that of all elements is joined")])
			.outputs([geo_in("Geometry").desc("What came in, with the values made for it"), geo_in("Generated Geometry")]),
		each,
	);
}
/// The left end asked from outside its zone: there are no rounds, so it hands on what it gets.
fn outside(r: &mut Run, n: &Node, end: &str) -> Result<()> {
	let l = r.sockets(n);
	r.partner(n, end)?;
	for o in &l.outputs {
		if l.inputs.iter().any(|i| i.name == o.name) {
			let v = r.input(n, &o.name)?;
			r.out(n, &o.name, v);
		} else if let Some(k) = Kind::of(o.kind) {
			r.out(n, &o.name, Field::one(Cell::zero(k)));
		}
	}
	Ok(())
}
