//! Every command in every situation, with its defaults and with whatever its description allows: nothing may break. After
//! each one the document is whole, one undo leads back exactly, redo forward again, and the file holds the same thing.
mod states;
mod values;
mod window;

// all cores, one folder and the language of the program: one test after the other
use crate::texts::LANGUAGE as ALONE;
use r3d_core::*;
use serde_json::{Value as Json, json};
use states::State;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use values::{Dice, Names};

/// What must be true of any document.
fn sound(d: &Document) -> Result<(), String> {
	let fine = |x: &[f32]| x.iter().all(|v| v.is_finite());
	for (_, m) in d.meshes.iter() {
		m.check().map_err(|e| format!("mesh {}: {e}", m.name))?;
		for (n, a) in &m.attrs {
			let good = match &a.data {
				AttrData::Bool(b) => b.iter().all(|v| *v < 2),
				AttrData::I32(b) => n != attr::MATERIAL || b.iter().all(|v| *v >= 0 && *v < 32768),
				AttrData::F32(b) => fine(b),
				AttrData::Vec2(b) => b.iter().all(|v| v.is_finite()),
				AttrData::Vec3(b) => b.iter().all(|v| v.is_finite()),
				AttrData::Vec4(b) => b.iter().all(|v| v.is_finite()),
			};
			if !good {
				return Err(format!("mesh {}: attribute {n} has values that make no sense", m.name));
			}
			let want = match n.as_str() {
				attr::MATERIAL | attr::SHARP_FACE | attr::SEL_FACE | attr::HIDE_FACE | attr::FACE_SET => Domain::Face,
				attr::SHARP_EDGE | attr::SEAM | attr::CREASE | attr::BEVEL_EDGE | attr::SEL_EDGE | attr::HIDE_EDGE => Domain::Edge,
				attr::CREASE_VERT | attr::BEVEL_VERT | attr::SEL_VERT | attr::HIDE_VERT | attr::MASK => Domain::Vertex,
				attr::SEL_UV | attr::PIN_UV => Domain::Corner,
				n if n.starts_with(attr::GROUP) => Domain::Vertex,
				_ => a.domain,
			};
			if want != a.domain {
				return Err(format!("mesh {}: attribute {n} is on {:?}", m.name, a.domain));
			}
		}
		let flat = m.faces() > 0 && m.corner_edges.iter().zip(m.corner_verts.iter()).any(|(e, v)| !m.edges[*e as usize].contains(v));
		if flat {
			return Err(format!("mesh {}: the edge of a corner is another one", m.name));
		}
		if m.shape_keys.iter().any(|k| k.positions.iter().any(|p| !p.is_finite())) {
			return Err(format!("mesh {}: a shape is not a number", m.name));
		}
	}
	let mats = |of: &str, l: &[Id<Material>]| match l.iter().find(|m| **m != Id::NONE && d.materials.get(**m).is_none()) {
		Some(m) => Err(format!("{of} has material {m:?} that is not there")),
		None => Ok(()),
	};
	for (_, m) in d.meshes.iter() {
		mats(&m.name, &m.materials)?;
	}
	for (_, m) in d.curves.iter() {
		mats(&m.name, &m.materials)?;
		if m.splines.iter().flat_map(|s| &s.points).any(|p| !(p.co.is_finite() && p.left.is_finite() && p.right.is_finite() && p.radius.is_finite() && p.tilt.is_finite())) {
			return Err(format!("curve {} has a point that is not a number", m.name));
		}
		if let Some(s) = m.splines.iter().find(|s| s.points.is_empty()) {
			return Err(format!("curve {} has a spline without points ({:?})", m.name, s.kind));
		}
	}
	for (i, o) in d.objects.iter() {
		mats(&o.name, &o.material_slots)?;
		if let Some(r) = o.data
			&& d.block(r).is_none()
		{
			return Err(format!("the data of {} is gone", o.name));
		}
		if !(o.location.is_finite() && o.rotation_euler.is_finite() && o.scale.is_finite() && o.rotation_quaternion.is_finite() && o.parent_inverse.is_finite() && o.rotation_axis_angle.is_finite()) {
			return Err(format!("the place of {} is not a number", o.name));
		}
		if o.parent != Id::NONE && d.objects.get(o.parent).is_none() {
			return Err(format!("the parent of {} is gone", o.name));
		}
		let (mut p, mut n) = (o.parent, 0);
		while let Some(x) = d.objects.get(p) {
			p = x.parent;
			n += 1;
			if p == i || n > 200 {
				return Err(format!("{} is its own ancestor", o.name));
			}
		}
		if !d.collections.iter().any(|c| c.1.objects.contains(&i)) {
			return Err(format!("{} is in no collection", o.name));
		}
		let mut names: Vec<&str> = o.modifiers.iter().map(|m| m.name.as_str()).collect();
		names.sort();
		if names.windows(2).any(|w| w[0] == w[1]) {
			return Err(format!("{} has two modifiers with the same name", o.name));
		}
	}
	for (i, c) in d.collections.iter() {
		if c.objects.iter().any(|o| d.objects.get(*o).is_none()) || c.children.iter().any(|o| d.collections.get(*o).is_none()) {
			return Err(format!("collection {} holds what is not there", c.name));
		}
		let mut l = c.objects.clone();
		l.sort();
		l.dedup();
		if l.len() != c.objects.len() {
			return Err(format!("collection {} holds something twice", c.name));
		}
		if c.children.contains(&i) {
			return Err(format!("collection {} holds itself", c.name));
		}
	}
	for (_, a) in d.armatures.iter() {
		for b in &a.bones {
			if !b.parent.is_empty() && a.bone(&b.parent).is_none() {
				return Err(format!("armature {}: the parent {} of {} is not there", a.name, b.parent, b.name));
			}
			if !(b.head.is_finite() && b.tail.is_finite() && b.roll.is_finite()) {
				return Err(format!("armature {}: bone {} is not a number", a.name, b.name));
			}
		}
		let mut names: Vec<&str> = a.bones.iter().map(|m| m.name.as_str()).collect();
		names.sort();
		if names.windows(2).any(|w| w[0] == w[1]) {
			return Err(format!("armature {}: two bones have the same name", a.name));
		}
	}
	for (_, a) in d.actions.iter() {
		for c in &a.curves {
			if let Some(k) = c.keys.iter().find(|k| !(k.frame.abs() < 1e30 && k.value.is_finite())) {
				return Err(format!("action {}: {} has a key at frame {} with the value {}", a.name, c.path, k.frame, k.value));
			}
			if c.keys.windows(2).any(|w| w[0].frame > w[1].frame) {
				return Err(format!("action {}: the keys of {} are out of order", a.name, c.path));
			}
		}
	}
	for (_, l) in d.lattices.iter() {
		// none at all: where they are at rest
		if !l.points.is_empty() && l.points.len() != l.dims().iter().product::<usize>() || l.points.iter().any(|p| !p.is_finite()) {
			return Err(format!("lattice {} has {} points for {:?}", l.name, l.points.len(), l.dims()));
		}
	}
	for (_, h) in d.hairs.iter() {
		if h.offsets.last().is_some_and(|l| *l as usize != h.points.len()) {
			return Err(format!("hair {} does not fit together", h.name));
		}
	}
	let tree = |of: String, t: &NodeTree| -> Result<(), String> {
		let mut ids: Vec<u32> = t.nodes.iter().map(|n| n.id).collect();
		ids.sort();
		if ids.windows(2).any(|w| w[0] == w[1]) {
			return Err(format!("{of}: two nodes have the same number"));
		}
		let mut names: Vec<&str> = t.nodes.iter().map(|n| n.name.as_str()).collect();
		names.sort();
		if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
			return Err(format!("{of}: two nodes are called {}", w[0]));
		}
		if let Some(l) = t.links.iter().find(|l| t.node(l.from).is_none() || t.node(l.to).is_none()) {
			return Err(format!("{of}: a link leads nowhere: {l:?}"));
		}
		if t.nodes.iter().any(|n| !n.location.is_finite()) {
			return Err(format!("{of}: a node is nowhere"));
		}
		Ok(())
	};
	d.materials.iter().try_for_each(|m| tree(format!("materials/{}", m.1.name), &m.1.nodes))?;
	d.worlds.iter().try_for_each(|m| tree(format!("worlds/{}", m.1.name), &m.1.nodes))?;
	d.node_groups.iter().try_for_each(|m| tree(format!("node_groups/{}", m.1.name), &m.1.nodes))?;
	d.scenes.iter().try_for_each(|m| tree(format!("scenes/{}", m.1.name), &m.1.compositor))?;
	for (_, s) in d.scenes.iter() {
		for (what, there) in [("collection", d.collections.get(s.collection).is_some()), ("camera", s.camera == Id::NONE || d.objects.get(s.camera).is_some()), ("active object", s.active == Id::NONE || d.objects.get(s.active).is_some()), ("world", s.world == Id::NONE || d.worlds.get(s.world).is_some())] {
			if !there {
				return Err(format!("the {what} of scene {} is gone", s.name));
			}
		}
		let mut names: Vec<&str> = s.strips.iter().map(|m| m.name.as_str()).collect();
		names.sort();
		if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
			return Err(format!("two strips are called {}", w[0]));
		}
		if let Some(x) = s.strips.iter().find(|x| !(x.start.is_finite() && x.length >= 1.0 && x.channel >= 1)) {
			return Err(format!("strip {} from {} for {} in channel {}", x.name, x.start, x.length, x.channel));
		}
	}
	for (_, w) in d.drawings.iter() {
		for l in &w.layers {
			let mut f: Vec<i32> = l.frames.iter().map(|f| f.frame).collect();
			f.sort();
			if f.windows(2).any(|w| w[0] == w[1]) {
				return Err(format!("drawing {}: layer {} has two frames at the same time", w.name, l.name));
			}
			if !l.parent.is_empty() && w.layer(&l.parent).is_none() {
				return Err(format!("drawing {}: the group {} of layer {} is not there", w.name, l.parent, l.name));
			}
		}
		let mut names: Vec<&str> = w.layers.iter().map(|m| m.name.as_str()).collect();
		names.sort();
		if names.windows(2).any(|w| w[0] == w[1]) {
			return Err(format!("drawing {}: two layers have the same name", w.name));
		}
	}
	Ok(())
}
/// The whole document as it goes into a file.
fn bytes(d: &Document) -> Result<Vec<u8>, String> {
	file::to_bytes(d).map_err(|e| format!("cannot be saved: {e:#}"))
}
const SAME: &str = "the same as JSON";
/// Where two documents are different, in words.
fn difference(a: &Document, b: &Document) -> String {
	fn go(a: &Json, b: &Json, path: String, out: &mut Vec<String>) {
		if a == b || out.len() > 4 {
			return;
		}
		match (a, b) {
			(Json::Object(x), Json::Object(y)) => x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))).for_each(|k| go(a.get(k).unwrap_or(&Json::Null), b.get(k).unwrap_or(&Json::Null), format!("{path}/{k}"), out)),
			(Json::Array(x), Json::Array(y)) if x.len() == y.len() => x.iter().zip(y).enumerate().for_each(|(i, (a, b))| go(a, b, format!("{path}/{i}"), out)),
			_ => out.push(format!("{path}: {} / {}", short(a), short(b))),
		}
	}
	let mut out = Vec::new();
	match (serde_json::to_value(a), serde_json::to_value(b)) {
		(Ok(a), Ok(b)) => go(&a, &b, String::new(), &mut out),
		_ => out.push("no JSON".into()),
	}
	if out.is_empty() { SAME.into() } else { out.join("; ") }
}
fn short(j: &Json) -> String {
	let s = j.to_string();
	s.chars().take(90).collect()
}

/// Commands that leave the document alone on purpose, or do what cannot be taken back or repeated here.
fn apart(id: &str) -> bool {
	matches!(id, "file.new" | "file.open" | "file.import_json" | "edit.undo" | "edit.redo" | "app.quit")
}

struct Bench {
	s: Session,
	folder: String,
	names: BTreeMap<usize, Names>,
}
/// How a command went; `Err` only for what must not happen.
enum Went {
	Well,
	Refused(String),
}
impl Bench {
	fn new(reg: &std::sync::Arc<Registry>, n: usize) -> Bench {
		let d = folder().join(format!("{n}"));
		std::fs::create_dir_all(&d).unwrap();
		Bench { s: Session::new(reg.clone()), folder: d.to_string_lossy().replace('\\', "/"), names: BTreeMap::new() }
	}
	fn names(&mut self, k: usize, st: &State) -> &Names {
		if !self.names.contains_key(&k) {
			self.s.reset(st.doc.clone(), None);
			let n = Names::new(&self.s, &self.folder);
			self.names.insert(k, n);
		}
		&self.names[&k]
	}
	/// One command on this document, with everything looked at that must hold afterwards.
	fn go(&mut self, doc: &Document, mode: Mode, id: &str, p: &Json) -> Result<Went, String> {
		let s = &mut self.s;
		s.reset(doc.clone(), None);
		s.mode = mode;
		self.step(id, p)
	}
	fn step(&mut self, id: &str, p: &Json) -> Result<Went, String> {
		let s = &mut self.s;
		let (before, mode) = s.snapshot();
		let steps = s.history().0.len();
		let r = s.run(id, p.clone());
		let undoes = s.reg.get(id).unwrap().undo == Undo::Step;
		let e = match r {
			Ok(_) => None,
			Err(e) => Some(format!("{e:#}")),
		};
		if let Some(e) = &e {
			if e.contains("internal error") || e.contains("panicked") || e.trim().is_empty() {
				return Err(e.clone());
			}
			if s.doc.stamp() != before.stamp() && bytes(&s.doc)? != bytes(&before)? {
				return Err(format!("failed ({e}) but changed: {}", difference(&before, &s.doc)));
			}
			return Ok(Went::Refused(e.clone()));
		}
		if apart(id) {
			return Ok(Went::Well);
		}
		if s.doc.stamp() == before.stamp() {
			return Ok(Went::Well);
		}
		sound(&s.doc)?;
		let (a, b) = (bytes(&before)?, bytes(&s.doc)?);
		let again = file::from_bytes(&b).map_err(|e| format!("cannot be loaded again: {e:#}"))?;
		if bytes(&again)? != b {
			return Err(format!("the file is not the same: {}", difference(&s.doc, &again)));
		}
		if !undoes {
			return Ok(Went::Well);
		}
		if s.history().0.len() != steps + 1 && steps < 200 {
			return Err(format!("{} undo steps instead of one", s.history().0.len() - steps));
		}
		let (after, mode2, frame) = (s.doc.clone(), s.mode, s.doc.active_scene().frame);
		s.undo();
		if s.mode != mode {
			return Err("undo does not lead back to the mode".into());
		}
		// the playhead stays where it is; walking it back brings every animated value to date, also ones that were not
		let same = |s: &mut Session, want: &Document, w: Vec<u8>, f: f64| -> Result<bool, String> {
			// arrays that were shared may be stored twice after undo: that is no other document
			let alike = |a: &Document, b: &Document, w: Vec<u8>| Ok(bytes(a)? == w || difference(b, a) == SAME);
			if s.doc.scene != want.scene || s.doc.active_scene().frame == f {
				return alike(&s.doc, want, w);
			}
			s.go_to_frame(f);
			let got = std::mem::replace(&mut s.doc, want.clone());
			s.go_to_frame(f);
			let want = std::mem::replace(&mut s.doc, got);
			let w = bytes(&want)?;
			alike(&s.doc, &want, w)
		};
		if !same(s, &before, a, before.active_scene().frame)? {
			return Err(format!("undo does not lead back: {}", difference(&before, &s.doc)));
		}
		s.redo();
		if s.mode != mode2 || !same(s, &after, b, frame)? {
			return Err(format!("redo does not lead forward: {}", difference(&after, &s.doc)));
		}
		Ok(Went::Well)
	}
}
fn folder() -> PathBuf {
	std::env::temp_dir().join(format!("r3d-tried-{}", std::process::id()))
}

struct Report {
	bad: Mutex<BTreeMap<String, (usize, String)>>,
	said: Mutex<BTreeMap<String, String>>,
	slow: Mutex<Vec<(u128, String)>>,
	never: Mutex<Vec<&'static str>>,
}
impl Report {
	fn new() -> Self {
		Report { bad: Default::default(), said: Default::default(), slow: Default::default(), never: Default::default() }
	}
	/// Of each kind of trouble with a command only the first.
	fn bad(&self, id: &str, e: String, how: String) {
		let k = format!("{id}: {}", e.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).take(70).collect::<String>());
		let mut l = self.bad.lock().unwrap();
		let x = l.entry(k).or_insert((0, format!("{id}: {}\n      {how}", e.chars().take(600).collect::<String>())));
		x.0 += 1;
		if x.0 == 1 && loud() {
			eprintln!("BAD {}", x.1);
		}
	}
	fn slow(&self, t: Instant, what: impl FnOnce() -> String) {
		let ms = t.elapsed().as_millis();
		if ms > 700 {
			let what = what();
			if loud() {
				eprintln!("slow {ms} ms {what}");
			}
			self.slow.lock().unwrap().push((ms, what));
		}
	}
	fn end(self) {
		let _ = std::fs::remove_dir_all(folder());
		if let Ok(to) = std::env::var("TRIED") {
			let mut o = String::new();
			let mut l = self.slow.into_inner().unwrap();
			l.sort_by_key(|x| std::cmp::Reverse(x.0));
			l.iter().for_each(|x| o += &format!("slow {} ms {}\n", x.0, x.1));
			self.never.lock().unwrap().iter().for_each(|x| o += &format!("never {x}\n"));
			self.said.lock().unwrap().iter().for_each(|(k, x)| o += &format!("said {k}: {x}\n"));
			std::fs::write(to, o).unwrap();
		}
		let bad = self.bad.into_inner().unwrap();
		assert!(bad.is_empty(), "{} things go wrong:\n{}", bad.len(), bad.values().map(|(n, t)| format!("  {n}x {t}")).collect::<Vec<_>>().join("\n"));
	}
}
/// Findings are told as they come, not only at the end.
fn loud() -> bool {
	std::env::var_os("TRIED").is_some()
}
/// `f` for every number below n, on several threads with a session each.
fn spread(reg: &std::sync::Arc<Registry>, n: usize, f: impl Fn(&mut Bench, usize) + Sync) {
	let next = AtomicUsize::new(0);
	std::thread::scope(|t| {
		for w in 0..std::env::var("THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(std::thread::available_parallelism().map_or(4, |n| n.get()).min(8)) {
			let (next, f) = (&next, &f);
			std::thread::Builder::new()
				.stack_size(8 << 20)
				.spawn_scoped(t, move || {
					let mut b = Bench::new(reg, w);
					loop {
						let i = next.fetch_add(1, Ordering::Relaxed);
						if i >= n {
							break;
						}
						f(&mut b, i);
					}
				})
				.unwrap();
		}
	});
}
fn setting() -> (std::sync::Arc<Registry>, Vec<State>) {
	let reg = crate::cli::registry();
	std::fs::create_dir_all(folder()).unwrap();
	// assets are kept and deleted here, not in the library of whoever runs this
	// SAFETY: one test at a time comes here, and none of the others changes the environment
	#[allow(unsafe_code)]
	unsafe {
		std::env::set_var("R3D_DATA", folder().join("data"))
	};
	// a name without a folder must not end up in the sources
	std::env::set_current_dir(folder()).unwrap();
	let l = states::all(&reg);
	for x in &l {
		sound(&x.doc).unwrap_or_else(|e| panic!("state {}: {e}", x.name));
	}
	(reg, l)
}
fn wanted(id: &str) -> bool {
	std::env::var("ONLY").map_or(true, |w| id.starts_with(&w)) && std::env::var("FROM").map_or(true, |w| id >= w.as_str())
}

/// Parameters are tried in as many situations as `places` allows, `rounds` handfuls of chance values in each.
/// No command gets more than `most` for its parameters.
fn every(places: usize, rounds: usize, most: Duration) {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let ids: Vec<&'static str> = reg.iter().map(|c| c.id).filter(|i| wanted(i)).collect();
	let r = Report::new();
	spread(&reg, ids.len(), |b, i| {
		let id = ids[i];
		if loud() {
			eprintln!("{i} {id}");
		}
		let schema = reg.get(id).unwrap().schema.clone();
		let (mut worked, mut tried, begin) = (false, 0, Instant::now());
		for (k, st) in states.iter().enumerate() {
			let mut one = |b: &mut Bench, p: Json| {
				let t = Instant::now();
				let how = || format!("in '{}' with {p}", st.name);
				match b.go(&st.doc, st.mode, id, &p) {
					Ok(Went::Well) => worked = true,
					Ok(Went::Refused(e)) => {
						r.said.lock().unwrap().entry(format!("{id}: {}", e.chars().filter(|c| !c.is_ascii_digit()).take(60).collect::<String>())).or_insert(format!("{e} [{}]", how()));
						r.slow(t, how);
						return false;
					}
					Err(e) => r.bad(id, e, how()),
				}
				r.slow(t, || format!("{id} {}", how()));
				true
			};
			let first = one(b, json!({}));
			// what is refused because of the situation is refused whatever the parameters are
			let mut s = Session::new(reg.clone());
			s.reset(st.doc.clone(), None);
			s.mode = st.mode;
			if reg.get(id).unwrap().available(&s).is_err() || tried >= places || begin.elapsed() > most {
				continue;
			}
			tried += first as usize;
			b.names(k, st);
			let names = b.names.remove(&k).unwrap();
			if first {
				// one parameter at a time through all it can be
				for (name, p) in schema["properties"].as_object().into_iter().flatten() {
					for v in values::choices(p, &schema) {
						if begin.elapsed() > most {
							break;
						}
						one(b, json!({ name: v }));
					}
				}
			}
			let mut d = Dice::new((i * 1000 + k) as u64 + 7);
			for n in 0..rounds {
				let p = values::params(&mut d, &names, id, &schema, &schema, if n % 2 == 0 { 0.25 } else { 0.7 }, 0);
				one(b, Json::Object(p));
			}
			b.names.insert(k, names);
		}
		if !worked {
			r.never.lock().unwrap().push(id);
		}
	});
	r.end();
}

#[test]
fn every_command_in_every_situation() {
	every(2, 1, Duration::from_secs(4));
}
#[test]
#[ignore = "a quarter of an hour"]
fn every_command_with_every_parameter_in_every_situation() {
	every(usize::MAX, std::env::var("ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(2), Duration::from_secs(600));
}

/// Files that commands ask for.
fn supplies(to: &std::path::Path) {
	let w = |n: &str, b: &[u8]| std::fs::write(to.join(n), b).unwrap();
	std::fs::create_dir_all(to.join("pbr")).unwrap();
	::image::RgbImage::from_fn(16, 12, |x, y| ::image::Rgb([x as u8 * 15, y as u8 * 20, 90])).save(to.join("still2.png")).unwrap();
	// four seconds with a knock every half second
	let v: Vec<u8> = (0..88200).flat_map(|i| { let t = (i % 11025) as f32 / 22050.0; (((-t * 30.0).exp() * (t * 600.0).sin() * 20000.0) as i16).to_le_bytes() }).collect();
	let n = v.len() as u32;
	let mut b = Vec::new();
	b.extend(b"RIFF");
	b.extend((36 + n).to_le_bytes());
	b.extend(b"WAVEfmt ");
	b.extend(16u32.to_le_bytes());
	b.extend([1, 0, 1, 0]);
	b.extend(22050u32.to_le_bytes());
	b.extend(44100u32.to_le_bytes());
	b.extend([2, 0, 16, 0]);
	b.extend(b"data");
	b.extend(n.to_le_bytes());
	b.extend(v);
	w("beat.wav", &b);
	w("font.ttf", include_bytes!("../../../../crates/r3d-geom/assets/inter-latin.ttf"));
	w("talk.srt", b"1\n00:00:00,100 --> 00:00:00,900\nHello\n\n2\n00:00:01,000 --> 00:00:02,000\nagain\n");
	w("table.cube", b"LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n");
	let npy = |kind: &str, shape: &str, data: Vec<u8>| {
		let mut h = format!("{{'descr': '{kind}', 'fortran_order': False, 'shape': {shape}, }}");
		while (10 + h.len() + 1) % 64 != 0 {
			h.push(' ');
		}
		h.push('\n');
		let mut b = b"\x93NUMPY\x01\x00".to_vec();
		b.extend((h.len() as u16).to_le_bytes());
		b.extend(h.as_bytes());
		b.extend(data);
		b
	};
	w("p.npy", &npy("<f4", "(4, 3)", [0f32, 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.].iter().flat_map(|v| v.to_le_bytes()).collect()));
	w("f.npy", &npy("<i4", "(1, 4)", [0i32, 1, 2, 3].iter().flat_map(|v| v.to_le_bytes()).collect()));
}
/// The list in deeds.txt.
#[test]
fn commands_do_what_they_are_for() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let r = Report::new();
	let mut parts: Vec<(&str, Vec<&str>)> = Vec::new();
	for l in include_str!("deeds.txt").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
		match l.strip_prefix("== ") {
			Some(n) => parts.push((n, Vec::new())),
			None => parts.last_mut().unwrap().1.push(l),
		}
	}
	spread(&reg, parts.len(), |b, i| {
		let (name, l) = &parts[i];
		let st = states.iter().find(|s| s.name == *name).unwrap_or_else(|| panic!("no situation {name}"));
		let to = folder().join(format!("deed{i}"));
		std::fs::create_dir_all(&to).unwrap();
		supplies(&to);
		let dir = to.to_string_lossy().replace('\\', "/");
		b.s.reset(st.doc.clone(), None);
		b.s.mode = st.mode;
		for l in l {
			let (id, p) = l.split_once(' ').unwrap();
			let p: Json = serde_json::from_str(&p.replace('$', &dir)).unwrap_or_else(|e| panic!("{l}: {e}"));
			if reg.get(id).is_none() {
				r.bad(id, "no such command".into(), l.to_string());
				continue;
			}
			let how = || format!("in '{name}': {l}");
			match b.step(id, &p) {
				Ok(Went::Well) => {}
				Ok(Went::Refused(e)) | Err(e) => r.bad(id, e, how()),
			}
		}
	});
	r.end();
}

/// A slip of the finger: numbers far too large or small, one parameter at a time. Run it with a limit on memory; the last
/// lines without an end tell which command does not come back.
#[test]
#[ignore = "minutes, and needs a limit on memory"]
fn numbers_beyond_reason() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let ids: Vec<&'static str> = reg.iter().map(|c| c.id).filter(|i| wanted(i)).collect();
	let r = Report::new();
	spread(&reg, ids.len(), |b, i| {
		let id = ids[i];
		let schema = reg.get(id).unwrap().schema.clone();
		for st in &states {
			if !matches!(b.go(&st.doc, st.mode, id, &json!({})), Ok(Went::Well)) {
				continue;
			}
			for (name, p) in schema["properties"].as_object().into_iter().flatten() {
				// pictures of 16384 x 16384 are allowed, and take all the memory this test may have
				if matches!(name.as_str(), "width" | "height") && (id.starts_with("paint.") || id.starts_with("bake.")) {
					continue;
				}
				for v in values::beyond(p, &schema) {
					let p = json!({ name: v });
					let t = Instant::now();
					let how = || format!("{id} {p} in '{}'", st.name);
					if loud() {
						eprintln!("begin {}", how());
					}
					if let Err(e) = b.go(&st.doc, st.mode, id, &p) {
						r.bad(id, e, how());
					}
					r.slow(t, how);
					if loud() {
						eprintln!("end {}", how());
					}
				}
			}
			break;
		}
	});
	r.end();
}

/// Commands one after the other, as they come.
fn walk(steps: usize, seeds: std::ops::Range<u64>, most: Duration) {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let ids: Vec<&'static str> = reg.iter().map(|c| c.id).filter(|i| wanted(i) && !apart(i)).collect();
	let r = Report::new();
	let begin = Instant::now();
	spread(&reg, (seeds.end - seeds.start) as usize, |b, i| {
		let seed = seeds.start + i as u64;
		let mut d = Dice::new(seed);
		let st = d.pick(&states).unwrap();
		b.s.reset(st.doc.clone(), None);
		b.s.mode = st.mode;
		let mut names = Names::new(&b.s, &b.folder);
		let mut done: Vec<String> = Vec::new();
		let mut n = 0;
		while n < steps && begin.elapsed() < most {
			// mostly what can be done here
			let id = *d.pick(&ids).unwrap();
			let c = reg.get(id).unwrap();
			if c.available(&b.s).is_err() && d.chance(0.97) {
				continue;
			}
			n += 1;
			let p = Json::Object(values::params(&mut d, &names, id, &c.schema, &c.schema, 0.3, 0));
			let t = Instant::now();
			if std::env::var_os("TALK").is_some() {
				eprintln!("begin {seed} {id} {p}");
			}
			let went = b.step(id, &p);
			if std::env::var_os("TALK").is_some() {
				eprintln!("end {seed} {id} {p}");
			}
			let how = || format!("seed {seed}, from '{}': {} {id} {p}", st.name, done.iter().rev().take(6).rev().cloned().collect::<Vec<_>>().join(" "));
			r.slow(t, how);
			match went {
				Ok(Went::Well) => {
					done.push(format!("{id} {p};"));
					names = Names::new(&b.s, &b.folder);
					let size: usize = b.s.doc.meshes.iter().map(|m| m.1.verts()).sum::<usize>() + b.s.doc.objects.len() * 100;
					// three levels of subdivision on what is there already are millions of faces
					let deep = b.s.doc.objects.iter().flat_map(|o| &o.1.modifiers).any(|m| ["levels", "render_levels"].iter().any(|k| m.params.get(*k).and_then(|v| v.as_i64()).unwrap_or(0) > 2));
					if size > 60_000 || deep {
						break;
					}
				}
				Ok(Went::Refused(_)) => {}
				Err(e) => {
					r.bad(id, e, how());
					break;
				}
			}
		}
	});
	r.end();
}
#[test]
fn a_walk_through_the_commands() {
	walk(60, 0..60, Duration::from_secs(25));
}
#[test]
#[ignore = "minutes; WALKS, STEPS and FIRST choose how many"]
fn a_long_walk_through_the_commands() {
	let n = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
	let first = n("FIRST", 1000);
	walk(n("STEPS", 200) as usize, first..first + n("WALKS", 400), Duration::from_secs(n("SECONDS", 1200)));
}
