//! Nodes that steer how a graph runs: repeat zones, closures, bundles, menus. A shader has none of these when it is done;
//! they are followed while the code is written, so what they go by must be known by then.
use super::{Ctx, EMIT, Emit, Frame, Ty, float};
use crate::field::items;
use anyhow::{Result, anyhow, bail};
use r3d_core::defs::SocketKind;
use r3d_core::{Node, NodeTree, Value};
use rustc_hash::FxHashSet;
use std::sync::Arc;

/// Kinds the geometry nodes declare and that work here too.
const SHARED: &[(&str, Emit)] = &[
	("input_bool", input),
	("input_int", input),
	("input_vector", input),
	("input_menu", |_, _| Ok(())),
	("scene_time", scene_time),
	("implicit_conversion", convert),
	("menu_switch", menu_switch),
	("combine_bundle", combine),
	("separate_bundle", separate),
	("join_bundle", join),
	("repeat_input", repeat_input),
	("repeat_output", repeat_output),
	("closure_input", closure_input),
	("closure_output", closure_output),
	("evaluate_closure", evaluate),
];
/// Does a kind of node that is declared elsewhere work in shaders too?
pub fn works(kind: &str) -> bool {
	SHARED.iter().any(|s| s.0 == kind)
}
pub(super) fn register_all() {
	EMIT.write().extend(SHARED.iter().map(|(k, e)| (k.to_string(), *e)));
}

/// What a link carries that is no number.
#[derive(Clone)]
pub(super) enum Thing<'a> {
	Bundle(Vec<(String, (String, Ty))>),
	Closure(Arc<Vec<Frame<'a>>>, Arc<Node>),
}
/// A round of a zone: its nodes have values of their own in it.
#[derive(Clone)]
pub(super) struct Zone<'a> {
	start: u32,
	members: Arc<FxHashSet<u32>>,
	pub path: String,
	from: From<'a>,
}
/// Where the values at the start of a zone come from.
#[derive(Clone)]
enum From<'a> {
	Round(usize),
	Call(Arc<Vec<Frame<'a>>>, Arc<Node>),
}
impl Zone<'_> {
	pub fn holds(&self, n: u32) -> bool {
		self.members.contains(&n)
	}
}
/// Everything that hangs on the start of a zone; what does not is the same in all rounds.
fn members(t: &NodeTree, start: u32, end: u32) -> FxHashSet<u32> {
	let mut m = FxHashSet::default();
	let mut todo = vec![start];
	while let Some(n) = todo.pop() {
		if n != end && m.insert(n) {
			todo.extend(t.links.iter().filter(|l| l.from == n).map(|l| l.to));
		}
	}
	m
}
/// Most rounds a repeat zone may be written out for.
const ROUNDS: usize = 1000;

fn kind(k: SocketKind) -> Ty {
	Ty::of(k)
}
impl<'a> Ctx<'a> {
	fn frame(&self) -> &Frame<'a> {
		self.frames.last().unwrap()
	}
	fn thing(&mut self, t: Thing<'a>) -> String {
		self.things.push(t);
		(self.things.len() - 1).to_string()
	}
	pub(super) fn no_thing(&mut self) -> String {
		self.thing(Thing::Bundle(Vec::new()))
	}
	/// Nothing at all, as a value of a type.
	pub(super) fn zero(&mut self, ty: Ty) -> String {
		match ty {
			Ty::Float => "0.".into(),
			Ty::Bool => "false".into(),
			Ty::Vec => "vec3f(0.)".into(),
			Ty::Rgba => "vec4f(0.)".into(),
			Ty::Shader => self.empty(),
			Ty::Thing => self.no_thing(),
		}
	}
	fn other_end(&self, n: &Node, kind: &str) -> Result<&'a Node> {
		crate::field::partner(self.tree(), n, kind).ok_or_else(|| anyhow!("the zone has no other end"))
	}
	/// Work inside other frames, and come back.
	fn within<T>(&mut self, frames: Vec<Frame<'a>>, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
		self.deep += 1;
		if self.deep > 64 {
			self.deep -= 1;
			bail!("this calls itself without an end");
		}
		let old = std::mem::replace(&mut self.frames, frames);
		let r = f(self);
		self.frames = old;
		self.deep -= 1;
		r
	}
	/// What a socket holds, if that is known before the shader runs.
	pub(super) fn fixed(&mut self, n: &Node, socket: &str) -> Option<Value> {
		let Some(l) = self.tree().input_link(n.id, socket).cloned() else { return Some(self.constant(n, socket)) };
		let m = self.tree().node(l.from)?.clone();
		match m.kind.as_str() {
			_ if m.mute => None,
			"reroute" => self.fixed(&m, "Input"),
			"value" | "input_bool" | "input_int" | "input_menu" => Some(self.param(&m, "value")),
			"menu_switch" if l.from_socket == "Output" => {
				let s = self.chosen(&m).ok()?;
				self.fixed(&m, &s)
			}
			"group_input" => {
				let start = |t: &NodeTree| t.interface.iter().find(|i| !i.output && i.name == l.from_socket).map(|i| i.default.clone());
				let mut up = self.frames.clone();
				let inner = up.pop()?;
				let Some(call) = inner.call.clone() else { return start(inner.tree) };
				self.within(up, |c| Ok(if c.linked(&call, &l.from_socket) { c.fixed(&call, &l.from_socket) } else { call.inputs.get(&l.from_socket).cloned().filter(|v| *v != Value::None).or_else(|| start(inner.tree)) })).ok()?
			}
			"group" => {
				let g = self.doc.node_groups.get(m.group)?;
				let mut down = self.frames.clone();
				down.push(self.inside(&m, &g.nodes));
				let o = g.nodes.by_kind("group_output")?;
				self.within(down, |c| Ok(if c.linked(o, &l.from_socket) { c.fixed(o, &l.from_socket) } else { g.nodes.interface.iter().find(|i| i.output && i.name == l.from_socket).map(|i| i.default.clone()) })).ok()?
			}
			"repeat_input" if l.from_socket == "Iteration" => match &self.frame().zones.iter().rfind(|z| z.start == m.id)?.from {
				From::Round(i) => Some(Value::Int(*i as i64)),
				_ => None,
			},
			"closure_input" => {
				let (up, call) = self.caller(&m)?;
				self.within(up.to_vec(), |c| Ok(c.fixed(&call, &l.from_socket))).ok()?
			}
			_ => None,
		}
	}
	/// Socket of a menu switch that is on.
	fn chosen(&mut self, n: &Node) -> Result<String> {
		let v = self.fixed(n, "Menu").ok_or_else(|| anyhow!("a menu in a shader must be known before it runs"))?;
		let l = items(&self.param(n, "items"));
		Ok(l.iter().find(|i| Some(i.0.as_str()) == v.as_str()).or(l.first()).ok_or_else(|| anyhow!("the menu is empty"))?.0.clone())
	}
	/// Who runs the closure whose start this is.
	fn caller(&self, n: &Node) -> Option<(Arc<Vec<Frame<'a>>>, Arc<Node>)> {
		match &self.frame().zones.iter().rfind(|z| z.start == n.id)?.from {
			From::Call(f, c) => Some((f.clone(), c.clone())),
			_ => None,
		}
	}
	fn publish(&mut self, n: &Node, got: Vec<(String, Ty, String)>) {
		for (name, ty, e) in got {
			self.out(n, &name, ty, &e);
		}
	}
	/// The same sockets on both sides, for the ends of zones.
	fn row(&mut self, n: &Node, l: &[(String, Ty)]) -> Result<Vec<(String, Ty, String)>> {
		l.iter().map(|(s, ty)| Ok((s.clone(), *ty, self.input(n, s, *ty)?))).collect()
	}
}
fn typed(v: &Value) -> Vec<(String, Ty)> {
	items(v).into_iter().map(|(n, k)| (n, kind(k))).collect()
}

fn input(c: &mut Ctx, n: &Node) -> Result<()> {
	let v = c.param(n, "value");
	match n.kind.as_str() {
		"input_bool" => c.out(n, "Boolean", Ty::Bool, if v.as_bool() == Some(true) { "true" } else { "false" }),
		"input_int" => {
			let e = c.num(v.f32());
			c.out(n, "Integer", Ty::Float, &e);
		}
		_ => {
			let e = c.vec(v.vec3().to_array());
			c.out(n, "Vector", Ty::Vec, &e);
		}
	}
	Ok(())
}
fn scene_time(c: &mut Ctx, n: &Node) -> Result<()> {
	let s = c.doc.active_scene();
	for (o, v) in [("Seconds", s.frame / s.fps.max(0.01)), ("Frame", s.frame)] {
		let e = c.num(v as f32);
		c.out(n, o, Ty::Float, &e);
	}
	Ok(())
}
fn convert(c: &mut Ctx, n: &Node) -> Result<()> {
	let k = SocketKind::from_name(&c.ps(n, "data_type")).unwrap_or_default();
	let e = c.input(n, "Value", kind(k))?;
	c.out(n, "Value", kind(k), &if k == SocketKind::Int { format!("trunc({e})") } else { e });
	Ok(())
}
fn menu_switch(c: &mut Ctx, n: &Node) -> Result<()> {
	let on = c.chosen(n)?;
	let ty = kind(SocketKind::from_name(&c.ps(n, "data_type")).unwrap_or_default());
	let e = c.input(n, &on, ty)?;
	c.out(n, "Output", ty, &e);
	for (s, _) in items(&c.param(n, "items")).iter().filter(|i| i.0 != "Output") {
		c.out(n, s, Ty::Bool, if *s == on { "true" } else { "false" });
	}
	Ok(())
}

// ---- bundles
fn combine(c: &mut Ctx, n: &Node) -> Result<()> {
	let l = typed(&c.param(n, "items"));
	let l = c.row(n, &l)?.into_iter().map(|(s, t, e)| (s, (e, t))).collect();
	let e = c.thing(Thing::Bundle(l));
	c.out(n, "Bundle", Ty::Thing, &e);
	Ok(())
}
fn bundle(c: &Ctx, e: &str) -> Vec<(String, (String, Ty))> {
	match e.parse::<usize>().ok().and_then(|i| c.things.get(i)) {
		Some(Thing::Bundle(l)) => l.clone(),
		_ => Vec::new(),
	}
}
fn item(c: &Ctx, l: &[(String, (String, Ty))], path: &str) -> Option<(String, Ty)> {
	if let Some(i) = l.iter().find(|i| i.0 == path) {
		return Some(i.1.clone());
	}
	let (a, b) = path.split_once('/')?;
	item(c, &bundle(c, &l.iter().find(|i| i.0 == a)?.1.0), b)
}
fn separate(c: &mut Ctx, n: &Node) -> Result<()> {
	let e = c.input(n, "Bundle", Ty::Thing)?;
	let l = bundle(c, &e);
	for (s, ty) in typed(&c.param(n, "items")) {
		let e = match item(c, &l, &s) {
			Some((e, t)) => c.coerce(e, t, ty),
			None => c.zero(ty),
		};
		c.out(n, &s, ty, &e);
	}
	Ok(())
}
fn join(c: &mut Ctx, n: &Node) -> Result<()> {
	let mut all: Vec<(String, (String, Ty))> = Vec::new();
	let from: Vec<_> = c.tree().links.iter().filter(|l| l.to == n.id).map(|l| (l.from, l.from_socket.clone())).collect();
	for (f, s) in from {
		let (e, t) = c.output(f, &s)?;
		for i in if t == Ty::Thing { bundle(c, &e) } else { Vec::new() } {
			match all.iter_mut().find(|a| a.0 == i.0) {
				Some(a) => a.1 = i.1,
				None => all.push(i),
			}
		}
	}
	let e = c.thing(Thing::Bundle(all));
	c.out(n, "Bundle", Ty::Thing, &e);
	Ok(())
}

// ---- repeat
fn repeat_input(c: &mut Ctx, n: &Node) -> Result<()> {
	let z = c.frame().zones.iter().rfind(|z| z.start == n.id).cloned();
	let end = c.other_end(n, "repeat_output")?;
	let l = typed(&c.param(end, "items"));
	let round = match z.map(|z| z.from) {
		Some(From::Round(i)) => i,
		_ => 0,
	};
	let mut f = c.frames.clone();
	// before the first round there is what comes in from outside
	f.last_mut().unwrap().zones.retain(|z| z.start != n.id);
	if round > 0 {
		let z = turn(c, n, end, round - 1);
		f.last_mut().unwrap().zones.push(z);
	}
	let got = c.within(f, |c| c.row(if round > 0 { end } else { n }, &l))?;
	c.publish(n, got);
	c.out(n, "Iteration", Ty::Float, &float(round as f32));
	Ok(())
}
fn turn<'a>(c: &Ctx<'a>, start: &Node, end: &Node, i: usize) -> Zone<'a> {
	let m = c.frame().zones.iter().rfind(|z| z.start == start.id).map(|z| z.members.clone());
	Zone { start: start.id, members: m.unwrap_or_else(|| Arc::new(members(c.tree(), start.id, end.id))), path: format!("#{}.{i}", start.id), from: From::Round(i) }
}
fn repeat_output(c: &mut Ctx, n: &Node) -> Result<()> {
	let start = c.other_end(n, "repeat_input")?;
	let l = typed(&c.param(n, "items"));
	let v = c.fixed(start, "Iterations").ok_or_else(|| anyhow!("Iterations must be a plain number in a shader"))?;
	let rounds = v.f32().max(0.0) as usize;
	if rounds > ROUNDS {
		bail!("{rounds} rounds are too many for a shader, at most {ROUNDS} work");
	}
	let mut got = if rounds == 0 { c.row(start, &l)? } else { Vec::new() };
	for i in 0..rounds {
		let mut f = c.frames.clone();
		let z = turn(c, start, n, i);
		f.last_mut().unwrap().zones.push(z);
		got = c.within(f, |c| c.row(n, &l))?;
	}
	c.publish(n, got);
	Ok(())
}

// ---- closures
fn closure_output(c: &mut Ctx, n: &Node) -> Result<()> {
	let t = Thing::Closure(Arc::new(c.frames.clone()), Arc::new(n.clone()));
	let e = c.thing(t);
	c.out(n, "Closure", Ty::Thing, &e);
	Ok(())
}
fn closure_input(c: &mut Ctx, n: &Node) -> Result<()> {
	let end = c.other_end(n, "closure_output")?;
	let l = typed(&c.param(end, "inputs"));
	let (up, call) = c.caller(n).ok_or_else(|| anyhow!("a closure runs through Evaluate Closure"))?;
	let given = items(&c.param(&call, "inputs"));
	let got = c.within(up.to_vec(), |c| {
		l.iter()
			.map(|(s, ty)| {
				let e = match given.iter().find(|g| g.0 == *s) {
					Some(g) => {
						let e = c.input(&call, s, kind(g.1))?;
						c.coerce(e, kind(g.1), *ty)
					}
					None => c.zero(*ty),
				};
				Ok((s.clone(), *ty, e))
			})
			.collect()
	})?;
	c.publish(n, got);
	Ok(())
}
fn evaluate(c: &mut Ctx, n: &Node) -> Result<()> {
	let l = typed(&c.param(n, "outputs"));
	let e = c.input(n, "Closure", Ty::Thing)?;
	let Some(Thing::Closure(frames, end)) = e.parse::<usize>().ok().and_then(|i| c.things.get(i)).cloned() else {
		// without a closure values go on to the results of the same name
		let given = typed(&c.param(n, "inputs"));
		for (s, ty) in l {
			let e = match given.iter().find(|g| g.0 == s) {
				Some(g) => {
					let e = c.input(n, &s, g.1)?;
					c.coerce(e, g.1, ty)
				}
				None => c.zero(ty),
			};
			c.out(n, &s, ty, &e);
		}
		return Ok(());
	};
	let has = typed(&c.param(&end, "outputs"));
	let mut f = frames.to_vec();
	let me = f.last_mut().unwrap();
	let start = crate::field::partner(me.tree, &end, "closure_input").ok_or_else(|| anyhow!("the closure has no start"))?;
	let path = format!("@{}.{}", c.key(n.id, "").0, n.id);
	me.zones.push(Zone { start: start.id, members: Arc::new(members(me.tree, start.id, end.id)), path, from: From::Call(Arc::new(c.frames.clone()), Arc::new(n.clone())) });
	let used: Vec<(String, Ty)> = l.into_iter().filter(|o| c.used(n, &o.0)).collect();
	let got = c.within(f, |c| {
		used.into_iter()
			.map(|(s, ty)| {
				let e = match has.iter().find(|h| h.0 == s) {
					Some(h) => {
						let e = c.input(&end, &s, h.1)?;
						c.coerce(e, h.1, ty)
					}
					None => c.zero(ty),
				};
				Ok((s, ty, e))
			})
			.collect()
	})?;
	c.publish(n, got);
	Ok(())
}
