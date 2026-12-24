//! strip.*: everything a person or an agent can do in the video editor. All commands work inside the meta strip that is
//! open (`strip.meta_open`), or on the whole edit.
use super::defs::{Set, inputs, timed, transition};
use super::edit::{Board, Overlap, SAME, check};
use super::{media, place, sound, size_of};
use anyhow::{Result, anyhow, bail};
use r3d_core::commands::{fill_params, wild};
use r3d_core::defs::{DefKind, def, list};
use r3d_core::{Document, Modifier, PropMap, Registry, Session, Strip, Value};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

mod add;
mod change;
mod look;
mod marks;
mod out;
mod select;
mod speaker;
mod speed;

type Settings = BTreeMap<String, Json>;

/// Which strips.
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Which {
	/// Names of strips, * and ? stand for anything; empty = the selected ones
	strips: Vec<String>,
}
#[derive(Serialize)]
struct Done {
	/// names of the strips that were changed or made
	strips: Vec<String>,
}
fn done(b: &Board, l: &[usize]) -> Done {
	Done { strips: l.iter().map(|i| b.list[*i].name.clone()).collect() }
}
fn has_strips(s: &Session) -> Result<(), String> {
	if s.doc.active_scene().strips.is_empty() { Err("the video sequencer is empty; add films, pictures or sounds with strip.add_files".into()) } else { Ok(()) }
}
impl Which {
	/// Places in the list, in the order of the timeline.
	fn find(&self, s: &Session) -> Result<Vec<usize>> {
		let sc = s.doc.active_scene();
		let l = &sc.strips;
		let mut v: Vec<usize> = Vec::new();
		if self.strips.is_empty() {
			v.extend((0..l.len()).filter(|i| l[*i].selected && l[*i].meta == sc.open_meta));
			if v.is_empty() {
				bail!("no strip is selected; select some or give their names in 'strips'");
			}
		}
		for n in &self.strips {
			let k = v.len();
			match l.iter().position(|s| s.name == *n) {
				Some(i) => v.push(i),
				None => v.extend((0..l.len()).filter(|i| l[*i].meta == sc.open_meta && wild(n, &l[*i].name))),
			}
			if v.len() == k {
				let some: Vec<&str> = l.iter().take(12).map(|s| s.name.as_str()).collect();
				bail!("there is no strip '{n}'; there are {}{}", some.join(", "), if l.len() > 12 { ", ..." } else { "" });
			}
		}
		v.sort_unstable();
		v.dedup();
		v.sort_by(|a, b| l[*a].start.total_cmp(&l[*b].start).then(l[*a].channel.cmp(&l[*b].channel)));
		Ok(v)
	}
	/// The same without locked ones, and the strips to work on.
	fn open(&self, s: &Session) -> Result<(Board, Vec<usize>)> {
		let b = Board::new(&s.doc);
		let l = self.find(s)?;
		let v: Vec<usize> = l.iter().copied().filter(|i| !b.is_locked(&b.list[*i])).collect();
		if v.is_empty() {
			bail!("{} is locked; unlock it with strip.lock {{on: false}}", b.list[l[0]].name);
		}
		Ok((b, v))
	}
	/// One: the active strip when it is among them, or the first.
	fn one(&self, s: &Session) -> Result<usize> {
		let v = self.find(s)?;
		let sc = s.doc.active_scene();
		Ok(v.iter().copied().find(|i| sc.strips[*i].name == sc.active_strip).unwrap_or(v[0]))
	}
}
fn now(s: &Session) -> f64 {
	s.doc.active_scene().frame
}
/// The definition of a kind of strip or modifier.
fn known(kind: DefKind, id: &str) -> Result<std::sync::Arc<r3d_core::Def>> {
	def(kind, id).ok_or_else(|| {
		let l: Vec<String> = list(kind).iter().map(|d| d.id.clone()).collect();
		anyhow!("there is no {} '{id}'; there are {}", if kind == DefKind::Strip { "strip of the kind" } else { "strip modifier" }, l.join(", "))
	})
}
/// Settings that were given, checked; the others stay at their defaults.
fn given(doc: &Document, kind: DefKind, id: &str, p: &Settings) -> Result<PropMap> {
	let full = fill_params(doc, &*known(kind, id)?, p)?;
	Ok(full.into_iter().filter(|(k, _)| p.contains_key(k)).collect())
}
/// Whole frames, unless somebody works between them.
fn whole(f: f64) -> f64 {
	if (f - f.round()).abs() < 1e-3 { f.round() } else { f }
}

pub fn register(r: &mut Registry) {
	add::register(r);
	change::register(r);
	look::register(r);
	marks::register(r);
	out::register(r);
	select::register(r);
	speaker::register(r);
	speed::register(r);
}
