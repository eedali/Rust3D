//! Applies all animation of a document at one time. The plan is made once and used for every subframe.
use crate::expr::Expr;
use crate::{curve, nla};
use parking_lot::RwLock;
use r3d_core::glam::{Mat4, Quat, Vec3};
use r3d_core::reflect::{PropKind, Reflect, split, walk, walk_mut};
use r3d_core::{Action, AnimData, DataKind, DataRef, Document, Driver, DriverVar, Id, NlaStrip, Object, PoseBone, Value};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Properties of objects and bones that are written without going through their path.
#[derive(Clone, Copy)]
enum Chan {
	Location,
	Euler,
	Quaternion,
	AxisAngle,
	Scale,
}
fn chan(field: &str, comp: &str) -> Option<(Chan, u8)> {
	let i = match comp {
		"0" | "x" => 0,
		"1" | "y" => 1,
		"2" | "z" => 2,
		"3" | "w" => 3,
		_ => return None,
	};
	let c = match field {
		"location" => Chan::Location,
		"rotation_euler" => Chan::Euler,
		"rotation_quaternion" => Chan::Quaternion,
		"rotation_axis_angle" => Chan::AxisAngle,
		"scale" => Chan::Scale,
		_ => return None,
	};
	(i < 3 || matches!(c, Chan::Quaternion | Chan::AxisAngle)).then_some((c, i))
}
fn put_quat(q: &mut Quat, i: u8, v: f32) {
	match i {
		0 => q.x = v,
		1 => q.y = v,
		2 => q.z = v,
		_ => q.w = v,
	}
}
macro_rules! put {
	($o:expr, $c:expr, $i:expr, $v:expr) => {
		match $c {
			Chan::Location => $o.location[$i as usize] = $v,
			Chan::Euler => $o.rotation_euler[$i as usize] = $v,
			Chan::Quaternion => put_quat(&mut $o.rotation_quaternion, $i, $v),
			Chan::AxisAngle => $o.rotation_axis_angle[$i as usize] = $v,
			Chan::Scale => $o.scale[$i as usize] = $v,
		}
	};
}

/// Where the values of a list of curves go.
#[derive(Default)]
struct Targets {
	own: Vec<(u32, Chan, u8)>,
	/// sorted by bone name, like the pose
	bones: Vec<(String, Vec<(u32, Chan, u8)>)>,
	other: Vec<(u32, Vec<String>)>,
}
impl Targets {
	fn new<'a>(of: DataRef, paths: impl Iterator<Item = (u32, &'a str)>) -> Targets {
		let mut t = Targets::default();
		let mut place: FxHashMap<String, usize> = FxHashMap::default();
		for (i, p) in paths {
			let s = split(p);
			if of.kind == DataKind::Object {
				if let [f, c] = &s[..]
					&& let Some((c, k)) = chan(f, c)
				{
					t.own.push((i, c, k));
					continue;
				}
				if let [pose, bone, f, c] = &s[..]
					&& pose == "pose" && let Some((c, k)) = chan(f, c)
				{
					let n = *place.entry(bone.clone()).or_insert_with(|| {
						t.bones.push((bone.clone(), Vec::new()));
						t.bones.len() - 1
					});
					t.bones[n].1.push((i, c, k));
					continue;
				}
			}
			t.other.push((i, s));
		}
		t.bones.sort_by(|a, b| a.0.cmp(&b.0));
		t
	}
	/// False when something has no value at this moment and was left as it is.
	fn write(&self, x: &mut dyn Reflect, val: &impl Fn(u32) -> f64) -> bool {
		let mut all = true;
		for (i, p) in &self.other {
			let v = val(*i);
			if !v.is_finite() {
				all = false;
			} else if let Ok(f) = walk_mut(x, p) {
				let _ = f.assign(&Value::Float(v));
			}
		}
		all
	}
	fn write_object(&self, o: &mut Object, val: &impl Fn(u32) -> f64) -> bool {
		let mut all = true;
		for (i, c, k) in &self.own {
			let v = val(*i) as f32;
			if v.is_finite() {
				put!(o, c, *k, v);
			} else {
				all = false;
			}
		}
		let mut bone = |b: &mut PoseBone, l: &[(u32, Chan, u8)]| {
			for (i, c, k) in l {
				let v = val(*i) as f32;
				if v.is_finite() {
					put!(b, c, *k, v);
				} else {
					all = false;
				}
			}
		};
		if !self.bones.is_empty() {
			let mut missing = Vec::new();
			let mut have = o.pose.iter_mut().peekable();
			for (name, l) in &self.bones {
				while have.peek().is_some_and(|h| h.0 < name) {
					have.next();
				}
				match have.peek_mut().filter(|h| h.0 == name) {
					Some(h) => bone(h.1, l),
					None => missing.push((name, l)),
				}
			}
			for (name, l) in missing {
				bone(o.pose.entry(name.clone()).or_default(), l);
			}
		}
		self.write(o, val) && all
	}
}
enum What {
	Action(Arc<Action>),
	Mix(Box<nla::Mix>),
}
struct Block {
	of: DataRef,
	what: What,
	to: Targets,
}
impl Block {
	fn values(&self, t: f64) -> Option<Vec<f64>> {
		match &self.what {
			What::Mix(m) => Some(m.eval(t)),
			What::Action(_) => None,
		}
	}
	fn object(&self, o: &mut Object, t: f64) -> bool {
		match (&self.what, self.values(t)) {
			(_, Some(v)) => self.to.write_object(o, &|i| v[i as usize]),
			(What::Action(a), _) => {
				let t = nla::wrap(a, t);
				self.to.write_object(o, &|i| curve::eval(&a.curves[i as usize], t))
			}
			_ => true,
		}
	}
	fn any(&self, x: &mut dyn Reflect, t: f64) {
		match (&self.what, self.values(t)) {
			(_, Some(v)) => self.to.write(x, &|i| v[i as usize]),
			(What::Action(a), _) => {
				let t = nla::wrap(a, t);
				self.to.write(x, &|i| curve::eval(&a.curves[i as usize], t))
			}
			_ => true,
		};
	}
}

/// Final transforms, for drivers that read them. The crates above know constraints and bones.
pub trait Transforms {
	/// World matrix of an object.
	fn object(&self, id: Id<Object>) -> Mat4;
	/// World matrix of a pose bone.
	fn bone(&self, id: Id<Object>, name: &str) -> Option<Mat4>;
	/// Relative to the parent (and to the rest position, for bones), constraints counted.
	fn local(&self, id: Id<Object>, bone: Option<&str>) -> Option<Mat4>;
}
type Live = fn(&Document) -> Box<dyn Transforms>;
static LIVE: RwLock<Option<Live>> = RwLock::new(None);
pub fn register_transforms(f: Live) {
	*LIVE.write() = Some(f);
}
struct Plain(Document);
impl Transforms for Plain {
	fn object(&self, id: Id<Object>) -> Mat4 {
		self.0.world_matrix(id)
	}
	fn bone(&self, _: Id<Object>, _: &str) -> Option<Mat4> {
		None
	}
	fn local(&self, id: Id<Object>, bone: Option<&str>) -> Option<Mat4> {
		bone.is_none().then(|| self.0.objects.get(id).map(|o| o.basis()))?
	}
}

type Who = (Id<Object>, Option<String>);
enum Read {
	Prop(DataRef, Vec<String>),
	Distance(Who, Who),
	Turn(Who, Who),
	Transform(Who, String, String),
}
enum Arg {
	Frame,
	Time,
	Const(f64),
	Var(usize),
}
struct Drv {
	of: DataRef,
	path: Vec<String>,
	expr: Expr,
	args: Vec<Arg>,
	reads: Vec<Read>,
}
/// Why a driver does nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct DriverError {
	pub of: DataRef,
	/// driven property inside the datablock
	pub path: String,
	pub message: String,
}

/// `objects/Rig/pose/Hand`, `objects/Cube`, `Cube`, `Rig/pose/Hand`.
pub fn who(doc: &Document, p: &str) -> Option<Who> {
	let (r, rest) = doc.resolve(p).ok().filter(|r| r.0.kind == DataKind::Object).or_else(|| doc.resolve(&format!("objects/{p}")).ok())?;
	match &rest[..] {
		[] => Some((r.id()?, None)),
		[pose, bone, ..] if pose == "pose" => Some((r.id()?, Some(bone.clone()))),
		_ => None,
	}
}
pub const TRANSFORM_CHANNELS: &[&str] =
	&["loc_x", "loc_y", "loc_z", "rot_x", "rot_y", "rot_z", "rot_w", "scale_x", "scale_y", "scale_z", "scale_avg", "swing_x", "swing_y", "swing_z", "twist_x", "twist_y", "twist_z"];

/// Paths that begin with `self` are about the datablock that has the driver: they survive renaming and copying.
pub fn own_path(doc: &Document, of: DataRef, p: &str) -> String {
	match p.strip_prefix("self") {
		Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", doc.path_of(of)),
		_ => p.into(),
	}
}
fn read(doc: &Document, of: DataRef, v: &DriverVar) -> Result<Read, String> {
	let see = |p: &str| who(doc, &own_path(doc, of, p)).ok_or_else(|| format!("variable {}: no object or bone '{p}'", v.name));
	Ok(match v.kind.as_str() {
		"distance" => Read::Distance(see(&v.path)?, see(&v.other)?),
		"rotation_difference" => Read::Turn(see(&v.path)?, see(&v.other)?),
		"transform" => {
			let c = if v.channel.is_empty() { "loc_x" } else { &v.channel };
			if !TRANSFORM_CHANNELS.contains(&c) {
				return Err(format!("variable {}: no channel '{c}'; there are {}", v.name, TRANSFORM_CHANNELS.join(", ")));
			}
			Read::Transform(see(&v.path)?, c.into(), v.space.clone())
		}
		"" | "property" => {
			if v.path.is_empty() {
				return Err(format!("variable {} has no path", v.name));
			}
			let (r, p) = doc.resolve(&own_path(doc, of, &v.path)).map_err(|e| format!("variable {}: {e}", v.name))?;
			// a pose bone without a pose yet has the values of a resting one
			let missing_bone = r.kind == DataKind::Object && p.len() > 2 && p[0] == "pose" && walk(&PoseBone::default(), &p[2..]).is_ok();
			let x = doc.block(r).and_then(|b| walk(b, &p).ok()).map(|x| x.value());
			if !missing_bone && x.as_ref().is_none_or(|x| x.as_f64().is_none() && !matches!(x, Value::Str(_))) {
				return Err(format!("variable {}: '{}' is {}", v.name, v.path, if x.is_some() { "not a number" } else { "not there" }));
			}
			Read::Prop(r, p)
		}
		k => return Err(format!("variable {}: unknown kind '{k}' (property, distance, rotation_difference, transform)", v.name)),
	})
}
/// Everything that can be wrong with a driver, as a sentence.
pub fn check_driver(doc: &Document, of: DataRef, d: &Driver) -> Result<(), String> {
	compile(doc, of, d).map(|_| ())
}
fn compile(doc: &Document, of: DataRef, d: &Driver) -> Result<Drv, String> {
	let path = split(&d.path);
	let missing_bone = path.len() > 2 && path[0] == "pose" && walk(&PoseBone::default(), &path[2..]).is_ok();
	if !missing_bone && doc.block(of).and_then(|b| walk(b, &path).ok()).is_none() {
		return Err(format!("there is no property '{}' to drive", d.path));
	}
	let src = if d.expression.trim().is_empty() { d.vars.first().map(|v| v.name.clone()).unwrap_or_default() } else { d.expression.clone() };
	let expr = Expr::parse(&src).map_err(|e| e.to_string())?;
	let reads = d.vars.iter().map(|v| read(doc, of, v)).collect::<Result<Vec<_>, _>>()?;
	let args = expr
		.names()
		.iter()
		.map(|n| {
			Ok(match d.vars.iter().position(|v| v.name == *n) {
				Some(i) => Arg::Var(i),
				None => match n.as_str() {
					"frame" => Arg::Frame,
					"time" => Arg::Time,
					"e" => Arg::Const(std::f64::consts::E),
					n => return Err(format!("unknown name '{n}' in '{src}'; there are frame, time{}", d.vars.iter().map(|v| format!(", {}", v.name)).collect::<String>())),
				},
			})
		})
		.collect::<Result<Vec<_>, String>>()?;
	Ok(Drv { of, path, expr, args, reads })
}

/// What the plan was made from, to tell whether it still fits.
struct Source {
	of: DataRef,
	anim: AnimData,
	actions: Vec<(Id<Action>, u64)>,
	/// driver variables: path and what it led to
	links: Vec<(String, DataRef)>,
}
fn used_actions(a: &AnimData) -> Vec<Id<Action>> {
	fn strips(l: &[NlaStrip], out: &mut Vec<Id<Action>>) {
		for s in l {
			out.push(s.action);
			strips(&s.strips, out);
		}
	}
	let mut v = vec![a.action];
	a.nla.iter().for_each(|t| strips(&t.strips, &mut v));
	v.retain(|x| *x != Id::NONE);
	v
}
fn action_stamp(doc: &Document, id: Id<Action>) -> u64 {
	doc.actions.slot(id).map_or(0, |s| s.stamp)
}
macro_rules! with_anim {
	($($k:ident $f:ident),*) => {
		/// Kinds that can be animated.
		const KINDS: &[DataKind] = &[$(DataKind::$k),*];
		fn arena_stamp(doc: &Document, k: DataKind) -> u64 {
			match k { $(DataKind::$k => doc.$f.stamp(),)* _ => 0 }
		}
		fn each_animated(doc: &Document, k: DataKind, f: &mut dyn FnMut(DataRef, &AnimData)) {
			match k { $(DataKind::$k => for (i, x) in doc.$f.iter() { if !x.anim.is_empty() { f(i.into(), &x.anim) } },)* _ => {} }
		}
	};
}
with_anim!(Scene scenes, Object objects, Mesh meshes, Curve curves, Light lights, Camera cameras, Material materials, World worlds, Image images, NodeGroup node_groups, Armature armatures, Lattice lattices, Drawing drawings, Volume volumes, Hair hairs, Sound sounds);

pub struct Plan {
	objects: Vec<Block>,
	ids: Vec<Id<Object>>,
	rest: Vec<Block>,
	/// ordered so that a driver runs after those it reads
	drivers: Vec<Drv>,
	pub errors: Vec<DriverError>,
	sources: Vec<Source>,
	stamps: Vec<u64>,
	action_stamp: u64,
}

impl Plan {
	pub fn new(doc: &Document) -> Plan {
		let mut p = Plan { objects: Vec::new(), ids: Vec::new(), rest: Vec::new(), drivers: Vec::new(), errors: Vec::new(), sources: Vec::new(), stamps: KINDS.iter().map(|k| arena_stamp(doc, *k)).collect(), action_stamp: doc.actions.stamp() };
		let mut drivers = Vec::new();
		for k in KINDS {
			each_animated(doc, *k, &mut |of, a| {
				let layered = a.tweak.is_some() || a.nla.iter().any(|t| !t.mute && t.strips.iter().any(|s| !s.mute));
				let what = if layered { Some(What::Mix(Box::new(nla::Mix::new(doc, of, a)))) } else { doc.actions.arc(a.action).map(What::Action) };
				if let Some(what) = what {
					let to = match &what {
						What::Mix(m) => Targets::new(of, m.paths.iter().enumerate().map(|(i, p)| (i as u32, p.as_str()))),
						What::Action(a) => Targets::new(of, a.curves.iter().enumerate().filter(|c| !c.1.mute && (!c.1.keys.is_empty() || c.1.samples.is_some())).map(|(i, c)| (i as u32, c.path.as_str()))),
					};
					let b = Block { of, what, to };
					match of.id::<Object>() {
						Some(id) => {
							p.ids.push(id);
							p.objects.push(b);
						}
						None => p.rest.push(b),
					}
				}
				let mut links = Vec::new();
				for d in a.drivers.iter().filter(|d| !d.mute) {
					match compile(doc, of, d) {
						Ok(x) => drivers.push(x),
						Err(message) => p.errors.push(DriverError { of, path: d.path.clone(), message }),
					}
					links.extend(d.vars.iter().flat_map(|v| [&v.path, &v.other]).filter(|p| !p.is_empty()).filter(|p| !p.starts_with("self")).filter_map(|p| Some((p.clone(), target(doc, p)?))));
				}
				p.sources.push(Source { of, anim: a.clone(), actions: used_actions(a).into_iter().map(|a| (a, action_stamp(doc, a))).collect(), links });
			});
		}
		p.drivers = order(doc, drivers, &mut p.errors);
		p
	}
	/// Would `new` give the same plan? Cheap: only what changed is looked at.
	pub fn fits(&self, doc: &Document) -> bool {
		if !self.errors.is_empty() {
			return false;
		}
		let changed: Vec<bool> = KINDS.iter().zip(&self.stamps).map(|(k, s)| arena_stamp(doc, *k) != *s).collect();
		let actions = doc.actions.stamp() != self.action_stamp;
		if actions && self.sources.iter().any(|s| s.actions.iter().any(|a| action_stamp(doc, a.0) != a.1)) {
			return false;
		}
		let mut at = 0;
		for (k, c) in KINDS.iter().zip(&changed) {
			let n = self.sources[at..].iter().take_while(|s| s.of.kind == *k).count();
			let own = &self.sources[at..at + n];
			at += n;
			if *c {
				let (mut i, mut same) = (0, true);
				each_animated(doc, *k, &mut |of, a| {
					same = same && own.get(i).is_some_and(|s| s.of == of && s.anim == *a);
					i += 1;
				});
				if !same || i != n {
					return false;
				}
			}
		}
		// names may have moved to other things
		!changed.iter().any(|c| *c) || self.sources.iter().flat_map(|s| &s.links).all(|(p, r)| target(doc, p) == Some(*r))
	}
	pub fn is_empty(&self) -> bool {
		self.objects.is_empty() && self.rest.is_empty() && self.drivers.is_empty()
	}
	/// Datablocks that this plan writes to.
	pub fn touched(&self) -> impl Iterator<Item = DataRef> + '_ {
		self.objects.iter().chain(&self.rest).map(|b| b.of).chain(self.drivers.iter().map(|d| d.of))
	}

	/// Write the values of time `t` into `doc` (a cheap clone of the edited one). False when some properties have no
	/// value at this moment and were left alone.
	pub fn apply(&self, doc: &mut Document, t: f64) -> bool {
		let all = AtomicBool::new(true);
		doc.objects.update_many(&self.ids, |i, o| if !self.objects[i].object(o, t) { all.store(false, Ordering::Relaxed) });
		for b in &self.rest {
			if let Some(x) = doc.block_mut(b.of) {
				b.any(x, t);
			}
		}
		self.follow(doc, t) && all.into_inner()
	}
	/// Only the drivers. What stays the same is not written, so that nothing is worked out again for it.
	pub fn follow(&self, doc: &mut Document, t: f64) -> bool {
		let mut all = true;
		let fps = doc.active_scene().fps;
		let mut live: Option<Box<dyn Transforms>> = None;
		let (mut vars, mut args) = (Vec::new(), Vec::new());
		for d in &self.drivers {
			vars.clear();
			for r in &d.reads {
				if !matches!(r, Read::Prop(..)) && live.is_none() {
					live = Some(LIVE.read().map_or_else(|| Box::new(Plain(doc.clone())) as Box<dyn Transforms>, |f| f(doc)));
				}
				vars.push(value(doc, r, live.as_deref()));
			}
			args.clear();
			args.extend(d.args.iter().map(|a| match a {
				Arg::Frame => t,
				Arg::Time => t / fps,
				Arg::Const(c) => *c,
				Arg::Var(i) => vars[*i],
			}));
			let v = d.expr.eval(&args);
			all &= v.is_finite();
			if !v.is_finite() || doc.block(d.of).and_then(|b| walk(b, &d.path).ok()).and_then(|p| if matches!(p.kind(), PropKind::Bool | PropKind::Enum(_)) { None } else { p.value().as_f64() }).is_some_and(|o| o == v || o == v as f32 as f64) {
				continue;
			}
			if d.of.kind == DataKind::Object
				&& d.path[0] == "pose"
				&& let Some(o) = doc.objects.get_mut(d.of.id().unwrap())
				&& !o.pose.contains_key(&d.path[1])
			{
				o.pose.insert(d.path[1].clone(), PoseBone::default());
			}
			if let Some(f) = doc.block_mut(d.of).and_then(|x| walk_mut(x, &d.path).ok()) {
				let _ = f.assign(&Value::Float(v));
			}
			if matches!(d.of.kind, DataKind::Object | DataKind::Armature | DataKind::Curve) {
				live = None;
			}
		}
		all
	}
}
/// The datablock a variable's path leads to.
fn target(doc: &Document, p: &str) -> Option<DataRef> {
	doc.resolve(p).ok().map(|r| r.0).or_else(|| who(doc, p).map(|w| w.0.into()))
}
/// A driver that reads a driven property comes later. Circles are cut and reported.
fn order(doc: &Document, list: Vec<Drv>, errors: &mut Vec<DriverError>) -> Vec<Drv> {
	let mut by: FxHashMap<DataRef, Vec<usize>> = FxHashMap::default();
	for (i, d) in list.iter().enumerate() {
		by.entry(d.of).or_default().push(i);
	}
	let needs = |d: &Drv| -> Vec<usize> {
		let mut out = Vec::new();
		let mut whole = FxHashSet::default();
		for r in &d.reads {
			match r {
				Read::Prop(of, p) => out.extend(by.get(of).into_iter().flatten().filter(|o| list[**o].path.starts_with(p) || p.starts_with(&list[**o].path))),
				Read::Distance(a, b) | Read::Turn(a, b) => whole.extend([a.0, b.0]),
				Read::Transform(a, _, s) if s == "transform" => {
					out.extend(by.get(&a.0.into()).into_iter().flatten().filter(|o| moves(&list[**o].path) && (a.1.is_none() || list[**o].path.get(1) == a.1.as_ref())));
				}
				Read::Transform(a, _, _) => {
					whole.insert(a.0);
				}
			}
		}
		for mut id in whole {
			for _ in 0..256 {
				out.extend(by.get(&id.into()).into_iter().flatten().filter(|o| moves(&list[**o].path) || list[**o].path[0] == "constraints"));
				match doc.objects.get(id) {
					Some(o) if o.parent != Id::NONE => id = o.parent,
					_ => break,
				}
			}
		}
		out
	};
	let need: Vec<Vec<usize>> = list.iter().map(needs).collect();
	let mut state = vec![0u8; list.len()];
	let mut out = Vec::with_capacity(list.len());
	for start in 0..list.len() {
		if state[start] != 0 {
			continue;
		}
		state[start] = 1;
		let mut stack = vec![(start, 0)];
		while let Some((i, k)) = stack.pop() {
			match need[i].get(k) {
				Some(&n) => {
					stack.push((i, k + 1));
					match state[n] {
						0 => {
							state[n] = 1;
							stack.push((n, 0));
						}
						1 if n != i => errors.push(DriverError { of: list[i].of, path: list[i].path.join("/"), message: format!("drivers in a circle: it reads {}/{}, which depends on it", doc.path_of(list[n].of), list[n].path.join("/")) }),
						_ => {}
					}
				}
				None => {
					state[i] = 2;
					out.push(i);
				}
			}
		}
	}
	let mut l: Vec<Option<Drv>> = list.into_iter().map(Some).collect();
	out.into_iter().filter_map(|i| l[i].take()).collect()
}
fn moves(p: &[String]) -> bool {
	matches!(p[0].as_str(), "location" | "rotation_euler" | "rotation_quaternion" | "rotation_axis_angle" | "scale" | "delta_location" | "delta_rotation" | "delta_scale" | "pose")
}

fn value(doc: &Document, r: &Read, live: Option<&dyn Transforms>) -> f64 {
	let live = || live.expect("made before the first use");
	let world = |w: &Who| match &w.1 {
		Some(b) => live().bone(w.0, b).unwrap_or_else(|| live().object(w.0)),
		None => live().object(w.0),
	};
	match r {
		Read::Prop(of, p) => match doc.block(*of).and_then(|b| walk(b, p).ok()).map(|v| v.value()) {
			Some(v) => v.as_f64().unwrap_or(0.0),
			None if p.len() > 2 => walk(&PoseBone::default(), &p[2..]).ok().and_then(|v| v.value().as_f64()).unwrap_or(0.0),
			None => 0.0,
		},
		Read::Distance(a, b) => world(a).w_axis.truncate().as_dvec3().distance(world(b).w_axis.truncate().as_dvec3()),
		Read::Turn(a, b) => {
			let q = |w| Quat::from_mat3(&r3d_core::decompose(world(w)).1);
			q(a).angle_between(q(b)) as f64
		}
		Read::Transform(w, c, space) => {
			let m = match space.as_str() {
				"transform" => doc.objects.get(w.0).map(|o| match &w.1 {
					Some(b) => o.pose.get(b).map(|p| p.matrix()).unwrap_or(Mat4::IDENTITY),
					None => o.basis(),
				}),
				"local" => live().local(w.0, w.1.as_deref()),
				_ => Some(world(w)),
			};
			channel(m.unwrap_or(Mat4::IDENTITY), c)
		}
	}
}
/// One number out of a matrix: `loc_x`, `rot_z`, `scale_avg`, `twist_y` (turn about an axis), `swing_y` (tilt of an axis) ...
pub fn channel(m: Mat4, c: &str) -> f64 {
	let (s, r, t) = r3d_core::decompose(m);
	let (what, axis) = c.split_once('_').unwrap_or((c, "x"));
	let i = match axis {
		"y" => 1,
		"z" => 2,
		"w" => 3,
		_ => 0,
	};
	(match what {
		"loc" => t[i.min(2)],
		"scale" if axis == "avg" => (s.x * s.y * s.z).abs().cbrt(),
		"scale" => s[i.min(2)],
		"rot" if i == 3 => Quat::from_mat3(&r).w,
		"rot" => r3d_core::mat_euler(r, r3d_core::RotationMode::Xyz)[i],
		"twist" => {
			let q = Quat::from_mat3(&r);
			let a = 2.0 * Vec3::new(q.x, q.y, q.z)[i.min(2)].atan2(q.w);
			if a > std::f32::consts::PI { a - std::f32::consts::TAU } else if a < -std::f32::consts::PI { a + std::f32::consts::TAU } else { a }
		}
		"swing" => r.col(i.min(2)).dot(Vec3::AXES[i.min(2)]).clamp(-1.0, 1.0).acos(),
		_ => 0.0,
	}) as f64
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::{Interp, Keyframe, NlaBlend, NlaExtend, NlaKind, NlaTrack, NlaTweak};
	fn doc() -> (Document, Id<Object>, Id<Object>) {
		let mut d = Document::new();
		let a = d.spawn(Object::new("A", None), None);
		let b = d.spawn(Object::new("B", None), None);
		(d, a, b)
	}
	fn var(n: &str, p: &str) -> DriverVar {
		DriverVar { name: n.into(), path: p.into(), ..Default::default() }
	}
	#[test]
	fn actions_drivers_and_flags() {
		let (mut d, a, b) = doc();
		let mut act = Action::default();
		act.curve_mut("location/0").keys = vec![Keyframe::with(0.0, 0.0, Interp::Linear), Keyframe::with(10.0, 5.0, Interp::Linear)].into();
		act.curve_mut("hide_render").keys = vec![Keyframe::with(0.0, 0.0, Interp::Constant), Keyframe::with(5.0, 1.0, Interp::Constant)].into();
		let act = d.add(act);
		d.objects.get_mut(a).unwrap().anim.action = act;
		// B.z = 2 * A.x, B.y = B.z + 1: order must be found
		let o = d.objects.get_mut(b).unwrap();
		o.anim.drivers.push(Driver { path: "location/1".into(), expression: "z + 1".into(), vars: vec![var("z", "objects/B/location/2")], mute: false });
		o.anim.drivers.push(Driver { path: "location/2".into(), expression: "2 * x".into(), vars: vec![var("x", "objects/A/location/0")], mute: false });
		let p = Plan::new(&d);
		let mut e = d.clone();
		p.apply(&mut e, 4.0);
		assert_eq!(e.objects.get(a).unwrap().location.x, 2.0);
		assert_eq!(e.objects.get(b).unwrap().location.to_array(), [0.0, 5.0, 4.0]);
		assert!(!e.objects.get(a).unwrap().hide_render);
		p.apply(&mut e, 6.0);
		assert!(e.objects.get(a).unwrap().hide_render);
		assert_eq!(d.objects.get(a).unwrap().location.x, 0.0, "the edited document stays as it is");
		// moving the playhead or an object leaves the plan alone; keys, drivers and names do not
		assert!(p.fits(&d));
		d.active_scene_mut().frame = 9.0;
		d.objects.get_mut(b).unwrap().location.x = 4.0;
		assert!(p.fits(&d));
		let mut n = d.clone();
		n.actions.get_mut(act).unwrap().curve_mut("location/0").keys[1].value = 3.0;
		assert!(!p.fits(&n));
		let mut n = d.clone();
		n.rename(a.into(), "Else");
		assert!(!p.fits(&n));
		let mut n = d.clone();
		n.objects.get_mut(b).unwrap().anim.drivers[0].mute = true;
		assert!(!p.fits(&n));
	}
	#[test]
	fn long_driver_chains_and_circles() {
		let mut d = Document::new();
		let ids: Vec<_> = (0..500).map(|i| d.spawn(Object::new(&format!("O{i}"), None), None)).collect();
		for (i, id) in ids.iter().enumerate().take(499) {
			d.objects.get_mut(*id).unwrap().anim.drivers.push(Driver { path: "location/0".into(), expression: "x + 1".into(), vars: vec![var("x", &format!("objects/O{}/location/0", i + 1))], mute: false });
		}
		let p = Plan::new(&d);
		assert!(p.errors.is_empty());
		let mut e = d.clone();
		p.apply(&mut e, 1.0);
		assert_eq!(e.objects.get(ids[0]).unwrap().location.x, 499.0);
		d.objects.get_mut(ids[499]).unwrap().anim.drivers.push(Driver { path: "location/0".into(), expression: "x".into(), vars: vec![var("x", "objects/O0/location")], mute: false });
		assert!(Plan::new(&d).errors.iter().any(|e| e.message.contains("circle")));
	}
	#[test]
	fn driver_variables_and_messages() {
		let (mut d, a, b) = doc();
		d.objects.get_mut(a).unwrap().location = Vec3::new(3.0, 4.0, 0.0);
		d.objects.get_mut(b).unwrap().rotation_euler = Vec3::new(0.0, 0.0, 0.6);
		let c = d.spawn(Object { parent: b, location: Vec3::X, ..Object::new("C", None) }, None);
		let mut run = |vars: Vec<DriverVar>, e: &str| -> Result<f64, String> {
			let o = d.objects.get_mut(c).unwrap();
			o.anim.drivers = vec![Driver { path: "location/2".into(), expression: e.into(), vars, mute: false }];
			let p = Plan::new(&d);
			if let Some(e) = p.errors.first() {
				return Err(e.message.clone());
			}
			let mut e = d.clone();
			p.apply(&mut e, 30.0);
			Ok(e.objects.get(c).unwrap().location.z as f64)
		};
		let kind = |k: &str, p: &str, o: &str, ch: &str, sp: &str| DriverVar { name: "v".into(), kind: k.into(), path: p.into(), other: o.into(), channel: ch.into(), space: sp.into() };
		let near = |a: Result<f64, String>, b: f64| assert!((a.clone().unwrap() - b).abs() < 1e-5, "{a:?} {b}");
		near(run(vec![kind("distance", "A", "objects/B", "", "")], "v"), 5.0);
		near(run(vec![kind("rotation_difference", "A", "B", "", "")], ""), 0.6);
		near(run(vec![kind("transform", "B", "", "rot_z", "")], "v * 2"), 1.2);
		near(run(vec![kind("transform", "B", "", "twist_z", "transform")], "v"), 0.6);
		near(run(vec![], "frame + time"), 31.0);
		near(run(vec![kind("property", "self/location/0", "", "", "")], "v"), 1.0);
		near(run(vec![kind("distance", "self", "B", "", "")], "v"), 1.0);
		for (v, e, m) in [
			(vec![var("x", "objects/Nobody/location/0")], "x", "Nobody"),
			(vec![var("x", "objects/A/location/0")], "y", "unknown name 'y'"),
			(vec![var("x", "objects/A/location/0")], "x +", "ends too early"),
			(vec![kind("transform", "A", "", "spin", "")], "v", "loc_x"),
			(vec![var("x", "objects/A/parent")], "x", "not a number"),
		] {
			let r = run(v, e).unwrap_err();
			assert!(r.contains(m), "{r}");
		}
	}
	fn ramp(d: &mut Document, path: &str, k: &[(f64, f64)]) -> Id<Action> {
		let mut act = Action::default();
		act.curve_mut(path).keys = k.iter().map(|k| Keyframe::with(k.0, k.1, Interp::Linear)).collect();
		d.add(act)
	}
	fn track(s: Vec<NlaStrip>) -> NlaTrack {
		NlaTrack { name: "T".into(), strips: s, ..Default::default() }
	}
	fn x_at(d: &Document, a: Id<Object>, t: f64) -> f32 {
		let mut e = d.clone();
		Plan::new(d).apply(&mut e, t);
		e.objects.get(a).unwrap().location.x
	}
	#[test]
	fn nla_layers() {
		let (mut d, a, _) = doc();
		let act = ramp(&mut d, "location/0", &[(1.0, 0.0), (11.0, 10.0)]);
		let s = NlaStrip { action: act, start: 20.0, end: 40.0, action_start: 1.0, action_end: 11.0, repeat: 2.0, ..Default::default() };
		let add = NlaStrip { blend: NlaBlend::Add, influence: 0.5, ..s.clone() };
		d.objects.get_mut(a).unwrap().anim.nla = vec![track(vec![s]), track(vec![add])];
		assert_eq!([22.0, 35.0, 100.0].map(|t| x_at(&d, a, t)), [3.0, 7.5, 15.0]);
		// the value written back by moving the playhead must not pile up
		d.objects.get_mut(a).unwrap().location.x = 99.0;
		assert_eq!(x_at(&d, a, 22.0), 3.0);
	}
	#[test]
	fn nla_transitions_metas_and_extension() {
		let (mut d, a, _) = doc();
		let up = ramp(&mut d, "location/0", &[(0.0, 0.0), (10.0, 10.0)]);
		let flat = ramp(&mut d, "location/0", &[(0.0, 30.0), (10.0, 30.0)]);
		let s = |act, start: f64| NlaStrip { action: act, start, end: start + 10.0, action_start: 0.0, action_end: 10.0, ..Default::default() };
		let tr = NlaStrip { kind: NlaKind::Transition, start: 10.0, end: 20.0, ..Default::default() };
		let list = vec![s(up, 0.0), tr, s(flat, 20.0)];
		d.objects.get_mut(a).unwrap().anim.nla = vec![track(list.clone())];
		for (t, want) in [(5.0, 5.0), (10.0, 10.0), (15.0, 20.0), (20.0, 30.0), (99.0, 30.0)] {
			assert!((x_at(&d, a, t) - want).abs() < 1e-5, "{t}: {}", x_at(&d, a, t));
		}
		// the same inside a meta strip, at half influence over the default 0
		let meta = NlaStrip { kind: NlaKind::Meta, start: 0.0, end: 30.0, influence: 0.5, strips: list, extend: NlaExtend::Nothing, ..Default::default() };
		d.objects.get_mut(a).unwrap().anim.nla = vec![track(vec![meta])];
		assert!((x_at(&d, a, 15.0) - 10.0).abs() < 1e-5);
		d.objects.get_mut(a).unwrap().location.x = 7.0;
		assert_eq!(x_at(&d, a, 31.0), 7.0, "nothing plays: the property keeps its value");
		// hold forward does not reach back
		let f = NlaStrip { extend: NlaExtend::HoldForward, ..s(flat, 20.0) };
		d.objects.get_mut(a).unwrap().anim.nla = vec![track(vec![f])];
		assert_eq!([x_at(&d, a, 5.0), x_at(&d, a, 50.0)], [7.0, 30.0]);
	}
	#[test]
	fn nla_combines_turns_and_scales() {
		let (mut d, a, _) = doc();
		let q = Quat::from_rotation_z(0.8);
		let mk = |d: &mut Document, q: Quat, s: f64| {
			let mut act = Action::default();
			for (i, v) in q.to_array().iter().enumerate() {
				act.curve_mut(&format!("rotation_quaternion/{i}")).keys = vec![Keyframe::new(0.0, *v as f64)].into();
			}
			act.curve_mut("scale/0").keys = vec![Keyframe::new(0.0, s)].into();
			d.add(act)
		};
		let (one, two) = (mk(&mut d, q, 2.0), mk(&mut d, Quat::from_rotation_z(0.4), 4.0));
		let s = |act, blend, influence| NlaStrip { action: act, start: 0.0, end: 10.0, action_start: 0.0, action_end: 10.0, blend, influence, ..Default::default() };
		let o = d.objects.get_mut(a).unwrap();
		o.rotation_mode = r3d_core::RotationMode::Quaternion;
		o.anim.nla = vec![track(vec![s(one, NlaBlend::Replace, 1.0)]), track(vec![s(two, NlaBlend::Combine, 0.5)])];
		let mut e = d.clone();
		Plan::new(&d).apply(&mut e, 5.0);
		let o = e.objects.get(a).unwrap();
		assert!(o.rotation_quaternion.angle_between(Quat::from_rotation_z(1.0)) < 1e-3, "{:?}", o.rotation_quaternion);
		assert!((o.scale.x - 4.0).abs() < 1e-5);
	}
	#[test]
	fn tweaking_a_strip_shows_it_in_place() {
		let (mut d, a, _) = doc();
		let up = ramp(&mut d, "location/0", &[(0.0, 0.0), (10.0, 10.0)]);
		let top = ramp(&mut d, "location/0", &[(0.0, 77.0)]);
		let s = NlaStrip { name: "S".into(), action: up, start: 20.0, end: 40.0, action_start: 0.0, action_end: 10.0, scale: 2.0, ..Default::default() };
		assert_eq!([nla::from_timeline(&s, 30.0), nla::from_timeline(&s, 50.0), nla::to_timeline(&s, 5.0)], [5.0, 15.0, 30.0]);
		let an = &mut d.objects.get_mut(a).unwrap().anim;
		an.nla = vec![track(vec![s])];
		an.action = top;
		assert_eq!(x_at(&d, a, 30.0), 77.0);
		let an = &mut d.objects.get_mut(a).unwrap().anim;
		(an.action, an.tweak) = (up, Some(NlaTweak { track: "T".into(), strip: "S".into(), stash: top }));
		assert_eq!(nla::action_frame(an, 30.0), 5.0);
		assert_eq!(x_at(&d, a, 30.0), 5.0);
	}
}
