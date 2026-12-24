//! `addon.*`: which add-ons there are, which may run, and a file to begin a new one with.
use crate::{Addon, Addons, Host, Place, files};
use anyhow::{Context, Result, anyhow, bail};
use r3d_core::{NoParams, Registry, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::sync::Arc;

const TEMPLATE: &str = include_str!("template.py");

#[derive(Deserialize, JsonSchema)]
struct Which {
	/// Name of the add-on, as addon.list has it
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Some_ {
	/// Name of the add-on; empty: all
	name: String,
}
#[derive(Deserialize, JsonSchema)]
struct Allow {
	/// Name of the add-on, as addon.list has it
	name: String,
	/// The hash addon.list has shown; it is refused when the files are others by now
	#[serde(default)]
	hash: String,
}
#[derive(Deserialize, JsonSchema)]
struct New {
	/// Name of the file: letters, digits and _
	name: String,
	/// Put it beside the open project instead of the folder of the user
	#[serde(default)]
	project: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Program {
	/// Path of the program python; empty: the one that is found
	program: String,
}
#[derive(Deserialize, JsonSchema)]
struct Event {
	/// load | save | frame | render_done
	event: String,
	/// What the handlers get to know
	#[serde(default)]
	info: Json,
}

fn host(s: &Session) -> Result<Arc<Host>> {
	Ok(s.ext_opt::<Addons>().context("there are no add-ons in this session")?.host.clone())
}
fn find(h: &Host, name: &str) -> Result<Addon> {
	let l = h.list();
	l.iter().find(|a| a.key() == name).or_else(|| l.iter().find(|a| a.name == name)).cloned().ok_or_else(|| anyhow!("no add-on '{name}'{}; new ones lie in {}", if l.is_empty() { String::new() } else { format!("; there are {}", l.iter().map(Addon::key).collect::<Vec<_>>().join(", ")) }, h.folder().map(|f| f.display().to_string()).unwrap_or_default()))
}
fn told(a: &Addon) -> Json {
	let mut j = json!({ "name": a.key(), "state": a.state(), "place": a.place, "path": a.path.display().to_string() });
	if let Some(m) = &a.manifest {
		j["about"] = json!(m.about);
		if !m.version.is_empty() {
			j["version"] = json!(m.version);
		}
		j["commands"] = m.commands.iter().map(|c| c.id.as_str()).collect();
		if !m.panels.is_empty() {
			j["panels"] = m.panels.iter().map(|p| p.title.as_str()).collect();
		}
		if !m.events.is_empty() {
			j["events"] = json!(m.events);
		}
	}
	if a.place == Place::Project {
		j["hash"] = json!(a.hash);
	}
	if !a.error.is_empty() {
		j["error"] = json!(a.error);
	}
	if !a.notes.is_empty() {
		j["notes"] = json!(a.notes);
	}
	j
}
/// Take in what was decided, and say how the add-on is now.
fn after(h: &Arc<Host>, s: &mut Session, name: &str) -> Result<Json> {
	h.scan();
	h.read(Some(s));
	h.install(s);
	let a = find(h, name)?;
	if a.on && !a.error.is_empty() {
		bail!("{}: {}", a.key(), a.error);
	}
	Ok(told(&a))
}

pub fn register(r: &mut Registry) {
	r.add::<NoParams, _, _>("addon.list", "List Add-ons", "Add-ons of the user, of the project and those that came with the program: whether they run, what they bring, what went wrong.", |s, _| {
		let h = host(s)?;
		h.scan();
		h.read(Some(s));
		h.install(s);
		Ok(json!({ "addons": h.list().iter().map(told).collect::<Vec<_>>(), "folder": h.folder().map(|f| f.display().to_string()), "python": h.python() }))
	})
	.no_undo()
	.slow();
	r.add::<Which, _, _>("addon.enable", "Switch on Add-on", "Let an add-on of the user, or one that came with the program, run from now on.", |s, a| {
		let h = host(s)?;
		h.scan();
		let x = find(&h, &a.name)?;
		if x.place == Place::Project {
			bail!("{} belongs to the project; look at it and allow it with addon.allow", x.key());
		}
		h.decide(|d| {
			if !d.enabled.contains(&x.name) {
				d.enabled.push(x.name.clone());
			}
		})?;
		if !x.error.is_empty() {
			h.forget(Some(&x.key()));
		}
		after(&h, s, &x.key())
	})
	.no_undo()
	.slow();
	r.add::<Which, _, _>("addon.disable", "Switch off Add-on", "Take the commands and panels of an add-on away; its file stays.", |s, a| {
		let h = host(s)?;
		h.scan();
		let x = find(&h, &a.name)?;
		h.decide(|d| {
			if x.place == Place::Project { d.allowed.retain(|y| *y != x.hash) } else { d.enabled.retain(|y| *y != x.name) }
		})?;
		after(&h, s, &x.key())
	})
	.no_undo()
	.slow();
	r.add::<Allow, _, _>("addon.allow", "Allow Add-on of the Project", "Let an add-on that lies beside the project run. It can do everything the user can do on this computer, so read it first. Changed files have to be allowed again.", |s, a| {
		if s.agent {
			bail!("a person decides this: in the window under Preferences, Add-ons, or in a terminal with r3d run addon.allow '{{\"name\": \"{}\"}}' --open PROJECT.r3d", a.name);
		}
		let h = host(s)?;
		h.scan();
		let x = h.list().into_iter().find(|x| x.place == Place::Project && (x.name == a.name || x.key() == a.name)).ok_or_else(|| anyhow!("the project has no add-on '{}'", a.name))?;
		if x.hash.is_empty() {
			bail!("{}: {}", x.key(), x.error);
		}
		if !a.hash.is_empty() && a.hash != x.hash {
			bail!("{} is not the one it was any more; look at it again", x.key());
		}
		h.decide(|d| {
			if !d.allowed.contains(&x.hash) {
				d.allowed.push(x.hash.clone());
			}
		})?;
		after(&h, s, &x.key())
	})
	.no_undo()
	.slow();
	r.add::<Some_, _, _>("addon.reload", "Reload Add-ons", "Read the file of an add-on again, or of all. An open window does this by itself when a file changes.", |s, a| {
		let h = host(s)?;
		h.scan();
		if a.name.is_empty() {
			h.forget(None);
			h.scan();
			h.read(Some(s));
			h.install(s);
			return Ok(Json::Array(h.list().iter().filter(|a| a.on).map(told).collect()));
		}
		let key = find(&h, &a.name)?.key();
		h.forget(Some(&key));
		after(&h, s, &key)
	})
	.no_undo()
	.slow();
	r.add::<New, _, _>("addon.new", "New Add-on", "Write a small add-on that works, with everything explained, and switch it on. Change its file then.", |s, a| {
		let h = host(s)?;
		let name = a.name.trim().trim_end_matches(".py").to_lowercase().replace([' ', '-'], "_");
		if !name.starts_with(|c: char| c.is_ascii_lowercase()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
			bail!("'{}' cannot be the name of a file with commands; take letters, digits and _, such as my_tools", a.name);
		}
		let dir = if a.project { crate::project(s).context("save the project first")?.join("addons") } else { h.folder().context("the folder of the user was not found")? };
		std::fs::create_dir_all(&dir).with_context(|| dir.display().to_string())?;
		let f = dir.join(format!("{name}.py"));
		if f.exists() || dir.join(&name).exists() {
			bail!("{} is there already", f.display());
		}
		std::fs::write(&f, TEMPLATE.replace("NAME", &name).replace("TITLE", &title(&name))).with_context(|| f.display().to_string())?;
		h.scan();
		let hash = files::hash(&f)?;
		// written a moment ago by the program itself
		h.decide(|d| if a.project { d.allowed.push(hash) } else if !d.enabled.contains(&name) { d.enabled.push(name.clone()) })?;
		after(&h, s, &if a.project { format!("project/{name}") } else { name })
	})
	.no_undo()
	.slow();
	r.add::<Some_, _, _>("addon.log", "Output of Add-ons", "The last lines add-ons have printed, and where their errors came from.", |s, a| {
		let l = host(s)?.lines();
		let l = l.iter().filter(|l| a.name.is_empty() || l.error.as_ref().is_some_and(|e| e.contains(&a.name)));
		Ok(Json::Array(l.rev().take(100).map(|l| if let Some(e) = &l.error { json!({ "error": l.params, "trace": e }) } else { l.params.clone() }).collect::<Vec<_>>().into_iter().rev().collect()))
	})
	.no_undo();
	r.add::<Program, _, _>("addon.python", "Python for Add-ons", "Use this Python to run add-ons, for example one that has NumPy.", |s, a| {
		let h = host(s)?;
		h.decide(|d| d.python = a.program.trim().into())?;
		h.restart();
		h.forget(None);
		h.scan();
		h.read(Some(s));
		h.install(s);
		h.try_python()
	})
	.no_undo()
	.slow();
	r.add::<Event, _, _>("addon.event", "Call Add-ons", "Call the functions add-ons have for an event, as the program does when it happens.", |s, a| {
		let h = host(s)?;
		let info = if a.info.is_object() { a.info } else { json!({ "file": s.path, "frame": s.doc.active_scene().frame }) };
		Ok(json!({ "called": h.tell(s, &a.event, info)? }))
	})
	.no_undo()
	.slow();
}
fn title(name: &str) -> String {
	name.split('_').filter(|w| !w.is_empty()).map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ")
}
