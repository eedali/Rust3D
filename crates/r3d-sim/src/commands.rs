//! Commands for simulations of every kind: giving objects physics, and keeping the result.
use crate::engine::{self, Base, Engine, Job, Key, physics_mod};
use crate::bake;
use anyhow::{Context, Result, bail};
use glam::Mat4;
use parking_lot::Mutex;

use r3d_core::commands::fill_params;
use r3d_core::defs::{self, DefKind};
use r3d_core::{Action, DataKind, Document, Id, Interp, Keyframe, Mesh, Modifier, Object, Registry, Session, ShapeKey, Value};
use r3d_eval::{Evaluator, Options, World};
use serde_json::{Value as Json, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub type PropMapJson = std::collections::BTreeMap<String, Json>;
params! {
	struct Add {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// rigid_body, joint, collision, force, flow, brush; or a modifier that simulates: cloth, soft_body, particles, hair_growth, fluid, ocean, dynamic_paint
		kind: String = "rigid_body".into(),
		/// Settings by name; defs.list {kind: physics} or {kind: modifier} shows them. On an object that has this kind already they are changed
		params: PropMapJson,
		/// Name of the entry; empty: that of the kind
		name: String,
	}
	struct Remove {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// Kind or name of the entry; empty: all physics, and all modifiers that simulate
		kind: String,
	}
	struct Copy {
		/// Object to copy from. Empty: the active object.
		from: String,
		/// Objects to copy to. Empty: the other selected objects.
		objects: Vec<String>,
		/// Kinds to copy; empty: all physics of the object
		kinds: Vec<String>,
	}
	struct Setup {
		/// Settings that all simulations share: speed, substeps, iterations, frame_start, frame_end, memory
		params: PropMapJson,
	}
	struct Which {
		/// Object names. Empty: every simulation of the scene; the rigid bodies count as one simulation
		objects: Vec<String>,
	}
	struct Bake {
		/// Objects whose simulations are baked. Empty: all of the scene. The rigid bodies are baked together.
		objects: Vec<String>,
		/// 1-250; empty: from the first frame of the simulation to the end of the scene
		frames: String,
		/// Folder; //name is next to the project. Empty: //sim
		folder: String,
		/// Return when it is done. Off: go on in the background, sim.status tells how far it is
		wait: bool = true,
	}
	struct Free {
		/// Object names. Empty: every simulation of the scene
		objects: Vec<String>,
		/// Also delete the files
		files: bool = true,
	}
	struct ToKeys {
		/// Rigid bodies to turn into keyframes. Empty: the selected ones, or all when none is selected
		objects: Vec<String>,
		/// 1-250; empty: the frames of the scene
		frames: String,
		/// Frames between two keys
		step: i32 = 1,
		/// Keep the rigid body settings, switched off
		keep: bool,
	}
	struct ToShapes {
		/// Objects with cloth or a soft body. Empty: the selected ones
		objects: Vec<String>,
		/// 1-250; empty: the frames of the scene
		frames: String,
		/// Frames between two shapes
		step: i32 = 1,
	}
}

/// First and last frame of `10-80`, or what is given.
fn span(s: &str, a: i32, b: i32) -> Result<(i32, i32)> {
	let s = s.trim();
	if s.is_empty() {
		return Ok((a, b.max(a)));
	}
	let n = |x: &str| x.trim().parse::<i32>().with_context(|| format!("'{s}' is not a range of frames like 1-250"));
	// a minus in front belongs to the number
	let (x, y) = match s[1..].find('-') {
		Some(i) => (n(&s[..i + 1])?, n(&s[i + 2..])?),
		None => (n(s)?, n(s)?),
	};
	if y < x {
		bail!("the last frame comes before the first");
	}
	Ok((x, y))
}
fn unique(want: &str, l: &[Modifier]) -> String {
	(0..).map(|i| if i == 0 { want.to_string() } else { format!("{want}.{i:03}") }).find(|n| !l.iter().any(|m| m.name == *n)).unwrap()
}
/// Scene settings are written out when the first simulation appears, so that they can be seen and keyed.
pub fn settle(doc: &mut Document) {
	let d = engine::world_def();
	if d.props.iter().any(|p| !doc.active_scene().simulation.contains_key(&p.name)) {
		let m = &mut doc.active_scene_mut().simulation;
		for (k, v) in d.defaults() {
			m.entry(k).or_insert(v);
		}
	}
}
/// Give an object a physics entry, or change the one it has.
pub fn give(doc: &mut Document, o: Id<Object>, kind: &str, given: &PropMapJson, name: &str) -> Result<String> {
	settle(doc);
	if let Some(d) = defs::def(DefKind::Physics, kind).filter(|d| d.id != "world") {
		let params = fill_params(doc, &d, given)?;
		let l = &mut doc.objects.get_mut(o).unwrap().physics;
		// several forces or joints on one object make sense, two rigid bodies do not
		if !matches!(kind, "force" | "joint")
			&& let Some(m) = l.iter_mut().find(|m| m.kind == kind)
		{
			for k in given.keys() {
				m.params.insert(k.clone(), params[k].clone());
			}
			m.show_viewport = true;
			return Ok(m.name.clone());
		}
		let name = unique(if name.is_empty() { &d.label } else { name }, l);
		l.push(Modifier { name: name.clone(), kind: kind.into(), params, ..Default::default() });
		return Ok(name);
	}
	let d = defs::def(DefKind::Modifier, kind).filter(|d| d.category == r3d_eval::PHYSICS).with_context(|| format!("no physics '{kind}'; there are {}", kinds().join(", ")))?;
	if !doc.objects.get(o).unwrap().data.is_some_and(|d| d.kind == DataKind::Mesh) {
		bail!("{} needs a mesh", d.label);
	}
	let params = fill_params(doc, &d, given)?;
	let l = &mut doc.objects.get_mut(o).unwrap().modifiers;
	if kind != "particles"
		&& let Some(m) = l.iter_mut().find(|m| m.kind == kind)
	{
		for k in given.keys() {
			m.params.insert(k.clone(), params[k].clone());
		}
		return Ok(m.name.clone());
	}
	let name = unique(if name.is_empty() { &d.label } else { name }, l);
	l.push(Modifier { name: name.clone(), kind: kind.into(), params, ..Default::default() });
	Ok(name)
}
pub fn kinds() -> Vec<String> {
	let a = defs::list(DefKind::Physics).into_iter().filter(|d| d.id != "world").map(|d| d.id.clone());
	a.chain(defs::list(DefKind::Modifier).into_iter().filter(|d| d.category == r3d_eval::PHYSICS).map(|d| d.id.clone())).collect()
}

// ---- baking
/// A bake on a thread of its own.
pub struct BakeJob {
	pub name: String,
	pub total: usize,
	pub done: std::sync::atomic::AtomicUsize,
	pub stop: Arc<AtomicBool>,
	pub finished: AtomicBool,
	pub error: Mutex<Option<String>>,
	/// what to write into the document when it is done
	pub results: Vec<(Job, String)>,
	settled: AtomicBool,
}
#[derive(Default)]
pub struct Bakes {
	pub jobs: Vec<Arc<BakeJob>>,
}
/// Jobs of the scene that belong to the named objects.
fn pick(s: &Session, names: &[String], base: &Base) -> Result<Vec<Job>> {
	if names.is_empty() {
		return Ok(base.jobs.clone());
	}
	let mut out = Vec::new();
	for n in names {
		let o = s.object(n)?;
		let before = out.len();
		out.extend(base.jobs.iter().filter(|j| matches!(j, Job::Modifier { object, .. } if *object == o)));
		if base.world && s.doc.objects.get(o).unwrap().physics.iter().any(|p| p.kind == "rigid_body") {
			out.push(Job::World);
		}
		if out.len() == before {
			bail!("{n} has no simulation");
		}
	}
	out.sort();
	out.dedup();
	Ok(out)
}
fn base_of(s: &Session) -> Result<Arc<Base>> {
	Base::of(&Evaluator::new(), &s.doc).context("nothing in this scene simulates; physics.add makes things fall, flow or burn")
}
fn set_bake(doc: &mut Document, j: Job, folder: &str) {
	match j {
		Job::World => {
			settle(doc);
			doc.active_scene_mut().simulation.insert("bake".into(), folder.into());
		}
		Job::Modifier { object, index } => {
			if let Some(m) = doc.objects.get_mut(object).and_then(|o| o.modifiers.get_mut(index as usize)) {
				m.params.insert("bake".into(), folder.into());
			}
		}
	}
}
fn start_bake(s: &mut Session, a: Bake) -> Result<Arc<BakeJob>> {
	let mut doc = s.doc.clone();
	let jobs = pick(s, &a.objects, &*base_of(s)?)?;
	// baked before: work it out anew
	jobs.iter().for_each(|j| set_bake(&mut doc, *j, ""));
	let base = Base::of(&Evaluator::new(), &doc).context("nothing to bake")?;
	let root = if a.folder.is_empty() { "//sim".to_string() } else { a.folder.trim_end_matches(['/', '\\']).to_string() };
	if root.starts_with("//") && s.path.is_none() {
		bail!("save the project first: the frames go into a folder next to it. Or give a `folder`");
	}
	let sc = doc.active_scene();
	let (end, fps) = (sc.frame_end, sc.fps);
	let mut list = Vec::new();
	let mut total = 0;
	for j in jobs {
		let (first, _) = span(&a.frames, engine::first_frame(&doc, j), end)?;
		let (_, last) = span(&a.frames, first, end)?;
		let name = match j {
			Job::World => "rigid bodies".to_string(),
			Job::Modifier { .. } => bake::safe(&engine::job_name(&doc, j).replace(" / ", " - ")),
		};
		let kind = match j {
			Job::World => "rigid_body".into(),
			Job::Modifier { object, index } => doc.objects.get(object).unwrap().modifiers[index as usize].kind.clone(),
		};
		let folder = format!("{root}/{name}");
		let path = s.abs_path(&folder);
		bake::Folder::begin(&path, &bake::Note { what: engine::job_name(&doc, j), kind, fps })?;
		total += (last - first + 1) as usize;
		list.push((base.key(j, true), folder, path, first, last));
	}
	let job = Arc::new(BakeJob {
		name: if list.len() == 1 { engine::job_name(&doc, list[0].0.job) } else { format!("{} simulations", list.len()) },
		total,
		done: Default::default(),
		stop: Arc::default(),
		finished: Default::default(),
		error: Mutex::default(),
		results: list.iter().map(|l| (l.0.job, l.1.clone())).collect(),
		settled: Default::default(),
	});
	let me = job.clone();
	std::thread::Builder::new().name("bake".into()).spawn(move || {
		let run = || -> Result<()> {
			// side by side in time: what depends on each other needs little memory that way
			let (a, b) = (list.iter().map(|l| l.3).min().unwrap_or(0), list.iter().map(|l| l.4).max().unwrap_or(0));
			for f in a..=b {
				for (key, _, path, first, last) in &list {
					if (*first..=*last).contains(&f) {
						let x = Engine::get().frame(&base, *key, f, Some(me.stop.clone()))?;
						x.save(&bake::file(path, f))?;
						me.done.fetch_add(1, Relaxed);
					}
				}
			}
			Ok(())
		};
		if let Err(e) = run() {
			*me.error.lock() = Some(format!("{e:#}"));
			for l in &list {
				let _ = bake::wipe(&l.2);
			}
		}
		me.finished.store(true, Relaxed);
	})?;
	s.ext::<Bakes>().jobs.push(job.clone());
	Ok(job)
}
/// Write finished background bakes into the document. A window calls this once per frame.
pub fn finish(s: &mut Session) -> Vec<Arc<BakeJob>> {
	let Some(b) = s.ext_mut::<Bakes>() else { return Vec::new() };
	let done: Vec<_> = b.jobs.iter().filter(|j| j.finished.load(Relaxed) && !j.settled.swap(true, Relaxed)).cloned().collect();
	b.jobs.retain(|j| !j.settled.load(Relaxed));
	for j in &done {
		if j.error.lock().is_none() {
			let before = s.snapshot();
			for (job, f) in &j.results {
				set_bake(&mut s.doc, *job, f);
				forget(&s.doc, *job);
			}
			s.commit("Bake Simulation", before);
		}
	}
	done
}
/// A folder that was written anew has the same name: what was read from it before is old.
fn forget(doc: &Document, j: Job) {
	if let Some(b) = Base::of(&Evaluator::new(), doc) {
		for r in [false, true] {
			let k: Key = b.key(j, r);
			Engine::get().forget(k);
		}
	}
}
fn run_bake(s: &mut Session, a: Bake) -> Result<Json> {
	let wait = a.wait;
	let j = start_bake(s, a)?;
	if !wait {
		return Ok(json!({ "job": j.name, "frames": j.total }));
	}
	while !j.finished.load(Relaxed) {
		std::thread::sleep(std::time::Duration::from_millis(5));
	}
	j.settled.store(true, Relaxed);
	s.ext::<Bakes>().jobs.retain(|x| !Arc::ptr_eq(x, &j));
	if let Some(e) = j.error.lock().clone() {
		bail!("{e}");
	}
	for (job, f) in &j.results {
		set_bake(&mut s.doc, *job, f);
		forget(&s.doc, *job);
	}
	Ok(json!({ "baked": j.results.iter().map(|r| json!({ "what": engine::job_name(&s.doc, r.0), "folder": r.1 })).collect::<Vec<_>>(), "frames": j.total }))
}
fn free(s: &mut Session, a: Free) -> Result<Json> {
	for j in &s.ext::<Bakes>().jobs {
		j.stop.store(true, Relaxed);
	}
	let base = base_of(s)?;
	let mut n = 0;
	for j in pick(s, &a.objects, &base)? {
		let f = engine::baked(&s.doc, j);
		if !f.is_empty() {
			if a.files {
				bake::wipe(&bake::full(&s.doc, &f))?;
			}
			set_bake(&mut s.doc, j, "");
			n += 1;
		}
		for r in [false, true] {
			Engine::get().forget(base.key(j, r));
		}
	}
	Ok(json!({ "freed": n }))
}
fn status(s: &mut Session, _: Which) -> Result<Json> {
	let bakes: Vec<Json> = s.ext::<Bakes>().jobs.iter().map(|j| json!({ "job": j.name, "done": j.done.load(Relaxed), "of": j.total, "finished": j.finished.load(Relaxed), "error": j.error.lock().clone() })).collect();
	let Some(base) = Base::of(&Evaluator::new(), &s.doc) else { return Ok(json!({ "simulations": [], "bakes": bakes })) };
	let l: Vec<Json> = Engine::get()
		.status(&base)
		.into_iter()
		.map(|t| {
			json!({
				"name": t.name, "kind": t.kind, "frame_start": t.start, "frame_end": t.end, "frames": t.have.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", "),
				"megabytes": (t.bytes as f64 / 1048576.0 * 10.0).round() / 10.0, "ms_per_frame": (t.ms_per_frame * 100.0).round() / 100.0, "baked": t.baked, "error": t.error,
			})
		})
		.collect();
	Ok(json!({ "simulations": l, "bakes": bakes }))
}

// ---- into plain animation
fn to_keys(s: &mut Session, a: ToKeys) -> Result<Json> {
	let has = |s: &Session, o: Id<Object>| s.doc.objects.get(o).is_some_and(|o| o.physics.iter().any(|p| p.kind == "rigid_body"));
	let mut l = s.targets(&a.objects).unwrap_or_default();
	if a.objects.is_empty() {
		l.retain(|o| has(s, *o));
		if l.is_empty() {
			l = s.doc.scene_objects(s.doc.scene).into_iter().filter(|o| has(s, *o)).collect();
		}
	}
	if let Some(o) = l.iter().find(|o| !has(s, **o)) {
		bail!("{} is no rigid body", s.doc.objects.get(*o).unwrap().name);
	}
	if l.is_empty() {
		bail!("no rigid bodies");
	}
	let sc = s.doc.active_scene();
	let (first, last) = span(&a.frames, sc.frame_start, sc.frame_end)?;
	let ev = Evaluator::new();
	// only what the simulation moves needs keys; the others have their own animation
	let mut rows: Vec<(Id<Object>, Object, Vec<(f64, [f32; 7])>)> = l.iter().map(|o| (*o, s.doc.objects.get(*o).unwrap().clone(), Vec::new())).collect();
	let mut f = first;
	while f <= last {
		let d = ev.at(&s.doc, f as f64);
		let w = World::new(&d);
		for (id, o, k) in &mut rows {
			if !d.live.placed.as_ref().is_some_and(|p| p.contains_key(id)) {
				continue;
			}
			let mut up = Mat4::IDENTITY;
			if o.parent != Id::NONE {
				up = w.matrix(o.parent);
				if let Some(b) = w.poses.get(&o.parent).and_then(|p| p.get(&o.parent_bone)) {
					up *= *b;
				}
				up *= o.parent_inverse;
			}
			o.set_basis(up.inverse() * w.matrix(*id));
			let r = match o.rotation_mode {
				r3d_core::RotationMode::Quaternion => o.rotation_quaternion.to_array(),
				r3d_core::RotationMode::AxisAngle => o.rotation_axis_angle.to_array(),
				_ => o.rotation_euler.extend(0.0).to_array(),
			};
			k.push((f as f64, [o.location.x, o.location.y, o.location.z, r[0], r[1], r[2], r[3]]));
		}
		f += a.step.max(1);
	}
	let mut keys = 0;
	let mut done = Vec::new();
	for (id, o, rows) in rows {
		if !rows.is_empty() {
			let act = match s.doc.actions.get(o.anim.action) {
				Some(_) => o.anim.action,
				None => s.doc.add(Action { name: format!("{}Action", o.name), ..Default::default() }),
			};
			let rot: &[&str] = match o.rotation_mode {
				r3d_core::RotationMode::Quaternion => &["rotation_quaternion/0", "rotation_quaternion/1", "rotation_quaternion/2", "rotation_quaternion/3"],
				r3d_core::RotationMode::AxisAngle => &["rotation_axis_angle/0", "rotation_axis_angle/1", "rotation_axis_angle/2", "rotation_axis_angle/3"],
				_ => &["rotation_euler/0", "rotation_euler/1", "rotation_euler/2"],
			};
			let x = s.doc.actions.get_mut(act).unwrap();
			for (i, p) in ["location/0", "location/1", "location/2"].iter().chain(rot).enumerate() {
				let c = x.curve_mut(p);
				let (a, b) = (rows[0].0, rows[rows.len() - 1].0);
				let mut old: Vec<Keyframe> = c.keys.iter().filter(|k| k.frame < a || k.frame > b).cloned().collect();
				let new = rows.iter().map(|(f, v)| Keyframe::with(*f, v[i] as f64, Interp::Linear));
				let at = old.partition_point(|k| k.frame < a);
				old.splice(at..at, new);
				keys += rows.len();
				c.keys = old.into();
			}
			s.doc.objects.get_mut(id).unwrap().anim.action = act;
		}
		done.push(o.name.clone());
	}
	for id in l {
		let p = &mut s.doc.objects.get_mut(id).unwrap().physics;
		if a.keep { p.iter_mut().filter(|p| p.kind == "rigid_body").for_each(|p| p.show_viewport = false) } else { p.retain(|p| p.kind != "rigid_body") }
	}
	Ok(json!({ "objects": done, "keys": keys }))
}
fn to_shapes(s: &mut Session, a: ToShapes) -> Result<Json> {
	let sc = s.doc.active_scene();
	let (first, last) = span(&a.frames, sc.frame_start, sc.frame_end)?;
	let mut out = Vec::new();
	let doc = s.doc.clone();
	for id in s.targets(&a.objects)? {
		let o = doc.objects.get(id).unwrap();
		let Some(index) = o.modifiers.iter().rposition(|m| matches!(m.kind.as_str(), "cloth" | "soft_body")) else {
			if a.objects.is_empty() {
				continue;
			}
			bail!("{} has neither cloth nor a soft body", o.name);
		};
		// the stack up to the simulation goes into the shapes, what follows stays
		let mut cut = doc.clone();
		cut.objects.get_mut(id).unwrap().modifiers.truncate(index + 1);
		let ev = Evaluator::new();
		let mut mesh: Option<Mesh> = None;
		let mut keys = Vec::new();
		let mut f = first;
		while f <= last {
			let d = ev.at(&cut, f as f64);
			let w = World::new(&d);
			let g = ev.geometry(&d, &w, id, &Options { time: f as f64, render: true, aspect: 1.0, camera: Id::NONE });
			let m = g.and_then(|g| g.mesh.clone()).context("the object shows no mesh")?;
			let base = mesh.get_or_insert_with(|| m.clone());
			if m.verts() != base.verts() {
				bail!("the number of vertices changes at frame {f}");
			}
			keys.push(ShapeKey { name: if keys.is_empty() { "Basis".into() } else { format!("Frame {f}") }, frame: f as f32, value: 0.0, positions: m.positions.clone(), ..Default::default() });
			f += a.step.max(1);
		}
		let mut m = mesh.context("no frames")?;
		m.shape_keys = keys;
		m.shape_absolute = true;
		m.name = format!("{} shapes", o.name);
		m.shape_time = first as f32;
		m.anim = Default::default();
		let n = m.shape_keys.len();
		let mut act = Action { name: format!("{} shapes", o.name), ..Default::default() };
		act.curve_mut("shape_time").keys = vec![Keyframe::with(first as f64, first as f64, Interp::Linear), Keyframe::with(last as f64, last as f64, Interp::Linear)].into();
		m.anim.action = s.doc.add(act);
		let m = s.doc.add(m);
		let x = s.doc.objects.get_mut(id).unwrap();
		x.data = Some(m.into());
		x.modifiers.drain(..=index);
		out.push(json!({ "object": o.name, "shapes": n }));
	}
	if out.is_empty() {
		bail!("select an object with cloth or a soft body");
	}
	Ok(json!(out))
}

pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("physics.add", "Add Physics", "Give objects physics: a rigid body, joint, collision, force field, or a modifier that simulates (cloth, particles, fluid ...). defs.list {kind: physics} shows the settings.", |s, a| {
		let mut out = serde_json::Map::new();
		for o in s.targets(&a.objects)? {
			let n = give(&mut s.doc, o, &a.kind, &a.params, &a.name)?;
			out.insert(s.doc.objects.get(o).unwrap().name.clone(), n.into());
		}
		Ok(Json::Object(out))
	});
	r.add::<Remove, _, _>("physics.remove", "Remove Physics", "Take physics off objects.", |s, a| {
		let mut n = 0;
		for o in s.targets(&a.objects)? {
			let x = s.doc.objects.get(o).unwrap();
			let gone = |m: &Modifier| a.kind.is_empty() || m.kind == a.kind || m.name == a.kind;
			let simulates = |m: &Modifier| physics_mod(m).is_some() || defs::def(DefKind::Modifier, &m.kind).is_some_and(|d| d.category == r3d_eval::PHYSICS);
			let c = x.physics.iter().filter(|m| gone(m)).count() + x.modifiers.iter().filter(|m| simulates(m) && gone(m)).count();
			if c > 0 {
				let x = s.doc.objects.get_mut(o).unwrap();
				x.physics.retain(|m| !gone(m));
				x.modifiers.retain(|m| !(simulates(m) && gone(m)));
				n += c;
			}
		}
		Ok(json!({ "removed": n }))
	})
	.menu("Object/Physics");
	r.add::<Copy, _, _>("physics.copy", "Copy Physics", "Give other objects the same physics settings.", |s, a| {
		let from = s.object(&a.from)?;
		let l: Vec<_> = s.targets(&a.objects)?.into_iter().filter(|o| *o != from).collect();
		if l.is_empty() {
			bail!("select the objects to copy to as well; the active one is copied from");
		}
		let x = s.doc.objects.get(from).unwrap().clone();
		let want = |m: &&Modifier| a.kinds.is_empty() || a.kinds.contains(&m.kind);
		let p: Vec<Modifier> = x.physics.iter().filter(want).cloned().collect();
		let m: Vec<Modifier> = x.modifiers.iter().filter(|m| physics_mod(m).is_some()).filter(want).cloned().map(|mut m| { m.params.insert("bake".into(), "".into()); m }).collect();
		if p.is_empty() && m.is_empty() {
			bail!("{} has no such physics", x.name);
		}
		for o in &l {
			let y = s.doc.objects.get_mut(*o).unwrap();
			y.physics.retain(|q| !p.iter().any(|p| p.kind == q.kind));
			y.physics.extend(p.iter().cloned());
			if y.data.is_some_and(|d| d.kind == DataKind::Mesh) {
				for m in &m {
					match y.modifiers.iter_mut().find(|q| q.kind == m.kind) {
						Some(q) => q.params = m.params.clone(),
						None => y.modifiers.push(m.clone()),
					}
				}
			}
		}
		Ok(json!({ "objects": l.len() }))
	})
	.menu("Object/Physics");
	r.add::<Setup, _, _>("sim.setup", "Simulation Settings", "Speed, substeps, frames and memory of all simulations of the scene; returns what they are now.", |s, a| {
		settle(&mut s.doc);
		let v = fill_params(&s.doc, &engine::world_def(), &a.params)?;
		let m = &mut s.doc.active_scene_mut().simulation;
		for k in a.params.keys() {
			m.insert(k.clone(), v[k].clone());
		}
		Ok(Value::Map(s.doc.active_scene().simulation.clone()).to_json())
	});
	r.add::<Which, _, _>("sim.status", "Simulation Status", "Which simulations the scene has, which frames are worked out or baked, what they cost, and what went wrong.", status).no_undo();
	r.add::<Bake, _, _>("sim.bake", "Bake Simulation", "Work simulations out and write them to disk next to the project. Baked frames are read from then on, whatever changes; sim.free goes back.", run_bake).menu("Object/Physics");
	r.add::<Free, _, _>("sim.free", "Free Bake", "Throw baked and remembered frames away, so that they are worked out anew. Also stops bakes that are running.", free).menu("Object/Physics");
	r.add::<ToKeys, _, _>("sim.to_keyframes", "Rigid Bodies to Keyframes", "Turn the motion of rigid bodies into ordinary keyframes.", to_keys).menu("Object/Physics");
	r.add::<ToShapes, _, _>("sim.to_shape_keys", "Simulation to Shape Keys", "Turn cloth and soft bodies into shapes that follow the time line.", to_shapes).menu("Object/Physics");
}
