//! Commands: the one way anything happens. Menus, shortcuts, the command line, Python and MCP call the same entries.
use crate::Session;
use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Undo {
	/// One undo step when the document changed
	Step,
	/// Never makes a step (selection of tools, queries, playback)
	None,
}

/// How the viewport turns mouse movement into the value of a parameter. The command is run again from the same start
/// for every movement, so it only has to be a function of the document and its parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
	/// distance in scene units, from the pointer's distance to the middle of the selection
	Length(&'static str),
	/// 0 to 1 across about 300 points
	Factor(&'static str),
	/// radians round the middle of the selection
	Angle(&'static str),
	/// a vector in the view plane, in scene units: the selection follows the pointer
	Vector(&'static str),
	/// the point under the pointer on the surface or the grid
	Point(&'static str),
}

type Run = dyn Fn(&mut Session, Json) -> Result<Json> + Send + Sync;
type Poll = dyn Fn(&Session) -> Result<(), String> + Send + Sync;

pub struct Command {
	/// `mesh.extrude`
	pub id: &'static str,
	pub label: &'static str,
	pub doc: &'static str,
	pub undo: Undo,
	pub schema: Json,
	/// default shortcuts: `E`, `Ctrl+B`, `edit:E`
	pub keys: Vec<&'static str>,
	/// menu path: `Mesh/Edge`
	pub menu: &'static str,
	/// parameter the mouse drives after the command was started from the viewport, and what one step of the drag means
	pub drag: Option<Drag>,
	/// whole number parameter the mouse wheel drives meanwhile (segments, cuts)
	pub wheel: Option<&'static str>,
	/// takes long: it tells how far it is (`progress`), and a window runs it beside itself
	pub slow: bool,
	/// name of the add-on that brought it; empty for commands of the program
	pub addon: &'static str,
	/// what its parameters can be set to, for the search: `cube` finds the command that adds shapes
	choices: String,
	run: Box<Run>,
	poll: Option<Box<Poll>>,
}

#[derive(Default, Deserialize, Serialize, JsonSchema)]
pub struct NoParams {}

/// The names a parameter can take, anywhere in a schema.
fn collect(j: &Json, out: &mut String) {
	match j {
		Json::Object(o) => o.iter().for_each(|(k, v)| match v.as_array().filter(|_| k == "enum") {
			Some(l) => l.iter().filter_map(Json::as_str).for_each(|s| {
				out.push_str(s);
				out.push(' ');
			}),
			None => collect(v, out),
		}),
		Json::Array(l) => l.iter().for_each(|v| collect(v, out)),
		_ => {}
	}
}

/// All commands by id.
pub struct Registry {
	list: BTreeMap<&'static str, Arc<Command>>,
	stamp: u64,
}
impl Default for Registry {
	fn default() -> Self {
		static NEXT: AtomicU64 = AtomicU64::new(1);
		Registry { list: BTreeMap::new(), stamp: NEXT.fetch_add(1, Relaxed) }
	}
}
/// The same text for as long as the program runs. Commands made while it runs need this; equal texts are kept once.
pub fn lasting(s: &str) -> &'static str {
	static KEPT: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
	let mut l = KEPT.lock();
	if let Some(t) = l.get(s) {
		return t;
	}
	let t: &'static str = Box::leak(s.into());
	l.insert(t);
	t
}

/// Returned by `add` to attach shortcuts, a menu or a condition.
pub struct Added<'a>(&'a mut Command);
impl Added<'_> {
	pub fn keys(self, k: &[&'static str]) -> Self {
		self.0.keys.extend_from_slice(k);
		self
	}
	pub fn menu(self, m: &'static str) -> Self {
		self.0.menu = m;
		self
	}
	pub fn poll(self, f: impl Fn(&Session) -> Result<(), String> + Send + Sync + 'static) -> Self {
		self.0.poll = Some(Box::new(f));
		self
	}
	/// Interactive use: the mouse drives this parameter.
	pub fn drag(self, d: Drag) -> Self {
		self.0.drag = Some(d);
		self
	}
	pub fn wheel(self, param: &'static str) -> Self {
		self.0.wheel = Some(param);
		self
	}
	pub fn slow(self) -> Self {
		self.0.slow = true;
		self
	}
	pub fn no_undo(self) -> Self {
		self.0.undo = Undo::None;
		self
	}
	/// The settings of a definition are parameters too (a flattened map in `P`): put them into the description.
	pub fn settings(self, d: &crate::defs::Def) -> Self {
		if let Some(o) = self.0.schema.as_object_mut() {
			let props = o.entry("properties").or_insert_with(|| Json::Object(Default::default()));
			for p in &d.props {
				if props.get(&p.name).is_some() {
					continue;
				}
				let mut j = serde_json::json!({ "description": p.desc, "default": p.default.to_json() });
				if !p.options.is_empty() {
					j["enum"] = p.options.iter().map(|o| Json::from(o.0.as_str())).collect();
				}
				props[&p.name] = j;
			}
		}
		self
	}
}

/// How often something can be done at most, by the names such numbers go by. A parameter says so itself with
/// `#[schemars(range(max = ..))]` where that is too much or too little.
const MOST: [(&str, u32); 12] = [("slot", 999), ("width", 65_536), ("height", 65_536), ("samples", 1 << 20), ("cuts", 1000), ("repeat", 100_000), ("iterations", 100_000), ("steps", 100_000), ("segments", 100_000), ("rings", 100_000), ("sides", 100_000), ("levels", 100)];
fn limit(schema: &mut serde_json::Map<String, Json>) {
	for (k, s) in schema.get_mut("properties").and_then(Json::as_object_mut).into_iter().flatten() {
		let Some(o) = s.as_object_mut() else { continue };
		let whole = o.get("type").is_some_and(|t| t == "integer" || t.as_array().is_some_and(|l| l.iter().any(|x| x == "integer")));
		if whole && let Some(m) = MOST.iter().find(|m| m.0 == k) {
			o.entry("maximum").or_insert(m.1.into());
		}
	}
}

impl Registry {
	/// Register a typed command. `P` documents itself: field comments become parameter descriptions.
	pub fn add<P, R, F>(&mut self, id: &'static str, label: &'static str, doc: &'static str, f: F) -> Added<'_>
	where
		P: DeserializeOwned + JsonSchema,
		R: Serialize,
		F: Fn(&mut Session, P) -> Result<R> + Send + Sync + 'static,
	{
		let mut schema = serde_json::to_value(schemars::schema_for!(P)).unwrap_or_default();
		if let Some(o) = schema.as_object_mut() {
			o.remove("$schema");
			o.remove("title");
			limit(o);
		}
		let run = move |s: &mut Session, p: Json| -> Result<Json> {
			let p = if p.is_null() { Json::Object(Default::default()) } else { p };
			let p: P = serde_json::from_value(p).with_context(|| format!("parameters of {id}"))?;
			Ok(serde_json::to_value(f(s, p)?)?)
		};
		assert!(!self.list.contains_key(id), "command {id} registered twice");
		let c = self.list.entry(id).or_insert(Arc::new(Command::new(id, label, doc, schema, run)));
		Added(Arc::get_mut(c).unwrap())
	}
	/// The commands of the program with these ones of add-ons instead of those it had, and those whose ids were taken already.
	pub fn with_addons(&self, l: Vec<Command>) -> (Registry, Vec<Command>) {
		let mut r = Registry { list: self.list.iter().filter(|c| c.1.addon.is_empty()).map(|(k, c)| (*k, c.clone())).collect(), ..Default::default() };
		let mut taken = Vec::new();
		for c in l {
			if r.list.contains_key(c.id) {
				taken.push(c);
			} else {
				r.list.insert(c.id, Arc::new(c));
			}
		}
		(r, taken)
	}
	/// Another number for every registry: whoever keeps something made from the commands sees that they changed.
	pub fn stamp(&self) -> u64 {
		self.stamp
	}
	pub fn get(&self, id: &str) -> Option<&Command> {
		self.list.get(id).map(|c| &**c)
	}
	pub fn iter(&self) -> impl Iterator<Item = &Command> {
		self.list.values().map(|c| &**c)
	}
	pub fn len(&self) -> usize {
		self.list.len()
	}
	pub fn is_empty(&self) -> bool {
		self.list.is_empty()
	}
	/// Best matches for a typed query, for the palette and for agents.
	pub fn search(&self, q: &str) -> Vec<&Command> {
		let words: Vec<String> = q.to_lowercase().split(|c: char| c.is_whitespace() || c == '.').filter(|w| !w.is_empty()).map(String::from).collect();
		let mut v: Vec<(i32, &Command)> = self
			.iter()
			.filter_map(|c| {
				let (id, label, doc) = (c.id.to_lowercase(), c.label.to_lowercase(), c.doc.to_lowercase());
				let mut score = 0;
				for w in &words {
					score += if label.starts_with(w.as_str()) {
						6
					} else if label.contains(w.as_str()) {
						4
					} else if id.contains(w.as_str()) {
						3
					} else if doc.contains(w.as_str()) {
						1
					} else if c.choices.contains(w.as_str()) {
						0
					} else {
						return None;
					};
				}
				Some((score * 100 - label.len() as i32, c))
			})
			.collect();
		v.sort_by_key(|x| (-x.0, x.1.id));
		v.into_iter().map(|x| x.1).collect()
	}
}
impl Command {
	/// A command without a type for its parameters: `run` gets them as they come.
	pub fn new(id: &'static str, label: &'static str, doc: &'static str, schema: Json, run: impl Fn(&mut Session, Json) -> Result<Json> + Send + Sync + 'static) -> Command {
		let mut choices = String::new();
		collect(&schema, &mut choices);
		Command { id, label, doc, undo: Undo::Step, choices, schema, keys: Vec::new(), menu: "", drag: None, wheel: None, slow: false, addon: "", run: Box::new(run), poll: None }
	}
	pub fn poll(mut self, f: impl Fn(&Session) -> Result<(), String> + Send + Sync + 'static) -> Command {
		self.poll = Some(Box::new(f));
		self
	}
	pub fn category(&self) -> &'static str {
		self.id.split('.').next().unwrap_or("")
	}
	pub fn available(&self, s: &Session) -> Result<(), String> {
		self.poll.as_ref().map_or(Ok(()), |p| p(s))
	}
	pub(crate) fn call(&self, s: &mut Session, p: Json) -> Result<Json> {
		self.available(s).map_err(|e| anyhow!("{}: {e}", self.id))?;
		let p = self.meant(p);
		self.known(&p)?;
		self.within(&p)?;
		(self.run)(s, p)
	}
	/// One name where a list is taken, `object` for `objects` and the other way round: clear enough to go on with.
	fn meant(&self, p: Json) -> Json {
		let Some(all) = self.schema.get("properties").and_then(Json::as_object) else { return p };
		let list = |k: &str| all.get(k).is_some_and(|s| s["type"] == "array" && s["items"]["type"] == "string");
		let Json::Object(p) = p else { return p };
		let more: Vec<String> = p.keys().cloned().collect();
		Json::Object(
			p.into_iter()
				.map(|(k, v)| {
					let (one, many) = (k.strip_suffix('s').unwrap_or(&k), format!("{k}s"));
					let k = match () {
						_ if all.contains_key(&k) => k,
						_ if list(&many) && !more.contains(&many) => many,
						_ if one != k && all.contains_key(one) && !more.iter().any(|m| m == one) && v.as_array().is_some_and(|l| l.len() == 1) => return (one.to_string(), v[0].clone()),
						// modifier.apply {"modifier": ...}
						_ if all.contains_key("name") && !more.iter().any(|m| m == "name") && self.id.split('.').next() == Some(&k) => "name".into(),
						_ => k,
					};
					let v = if v.is_string() && list(&k) { Json::Array(vec![v]) } else { v };
					(k, v)
				})
				.collect(),
		)
	}
	/// Whole numbers beyond the `maximum` of their description: a slip of the finger, that would take all memory.
	fn within(&self, p: &Json) -> Result<()> {
		let Some(all) = self.schema.get("properties").and_then(Json::as_object) else { return Ok(()) };
		for (k, v) in p.as_object().into_iter().flatten() {
			let (Some(v), Some(most)) = (v.as_f64(), all.get(k).and_then(|s| s["maximum"].as_f64())) else { continue };
			if v > most {
				return Err(anyhow!("{}: {k} goes up to {most}, not {v}", self.id));
			}
		}
		Ok(())
	}
	/// A parameter that does not exist is a mistake, never something to pass over.
	fn known(&self, p: &Json) -> Result<()> {
		let Some(p) = p.as_object().filter(|p| !p.is_empty()) else { return Ok(()) };
		if self.schema.get("additionalProperties").is_some_and(|a| a != &Json::Bool(false)) {
			return Ok(());
		}
		let all = self.schema.get("properties").and_then(Json::as_object);
		let Some(k) = p.keys().find(|k| !all.is_some_and(|a| a.contains_key(*k))) else { return Ok(()) };
		let names: Vec<&str> = all.into_iter().flat_map(|a| a.keys().map(String::as_str)).collect();
		let list = if names.is_empty() { "it takes none".to_string() } else { format!("it takes {}", names.join(", ")) };
		Err(anyhow!("{} has no parameter '{k}'; {list}", self.id))
	}
}
pub type SharedRegistry = Arc<Registry>;
