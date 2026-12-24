//! Where add-ons lie, which of them may run, and what is remembered about them.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Files of one add-on that are looked at; more means that somebody put a whole project into the folder.
const MOST: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
	/// came with the program
	Shipped,
	/// in the folder of the person at this computer
	User,
	/// beside the project that is open: anybody may have written it
	Project,
}

/// What `@r3d.command` said about a command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandInfo {
	pub id: String,
	pub label: String,
	pub doc: String,
	pub schema: Json,
	pub menu: String,
	pub keys: Vec<String>,
	pub needs: Vec<String>,
	pub slow: bool,
	pub undo: bool,
	pub limit: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelInfo {
	pub title: String,
	pub editor: String,
	pub tab: String,
	pub needs: Vec<String>,
}
/// What an add-on brings, as its file said when it was read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
	pub about: String,
	pub version: String,
	pub commands: Vec<CommandInfo>,
	pub panels: Vec<PanelInfo>,
	pub events: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Addon {
	pub name: String,
	pub place: Place,
	/// the file, or the folder with `__init__.py`
	pub path: PathBuf,
	/// it runs: switched on, or allowed
	pub on: bool,
	/// of everything it consists of; empty for those that are off
	pub hash: String,
	/// size and time of its files: another number means that it has to be read again
	pub sign: u64,
	pub manifest: Option<Arc<Manifest>>,
	/// why it does not run, and the whole story
	pub error: String,
	pub trace: String,
	/// what is wrong with single commands
	pub notes: Vec<String>,
}
impl Addon {
	/// Its name; those of projects are kept apart, because they may be called like one of the user.
	pub fn key(&self) -> String {
		if self.place == Place::Project { format!("project/{}", self.name) } else { self.name.clone() }
	}
	/// on, off, error, or that it waits to be allowed.
	pub fn state(&self) -> &'static str {
		match (self.on, self.place) {
			(true, _) if !self.error.is_empty() => "error",
			(true, _) => "on",
			(false, Place::Project) => "wants to run",
			(false, _) => "off",
		}
	}
}

/// What the person at this computer decided. Kept in `addons.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
	/// names of the user's and the shipped ones that run
	pub enabled: Vec<String>,
	/// hashes of those of projects that may run
	pub allowed: Vec<String>,
	/// the Python to use; empty: the one that is found
	pub python: String,
}
pub fn read<T: Default + for<'a> Deserialize<'a>>(f: &Path) -> T {
	let Ok(t) = std::fs::read_to_string(f) else { return T::default() };
	serde_json::from_str(&t).unwrap_or_else(|e| {
		log::warn!("{}: {e}", f.display());
		T::default()
	})
}
/// Whole or not at all: another window may read it at this moment.
pub fn write(f: &Path, v: &impl Serialize) -> Result<()> {
	std::fs::create_dir_all(f.parent().context("no folder")?)?;
	let t = f.with_extension(format!("{}.tmp", std::process::id()));
	std::fs::write(&t, serde_json::to_string_pretty(v)?)?;
	std::fs::rename(&t, f).with_context(|| f.display().to_string())
}

/// Files and folders with a name Python can import.
pub fn find(dir: &Path, place: Place) -> Vec<(String, PathBuf)> {
	let mut l: Vec<_> = std::fs::read_dir(dir)
		.into_iter()
		.flatten()
		.flatten()
		.filter_map(|e| {
			let p = e.path();
			let file = p.extension().is_some_and(|e| e == "py") && p.is_file();
			let n = (if file { p.file_stem() } else { p.file_name() })?.to_str()?.to_string();
			let good = !n.starts_with(['_', '.']) && n.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
			(good && (file || p.join("__init__.py").is_file())).then_some((n, p))
		})
		.collect();
	l.sort();
	log::debug!("{} add-ons in {} ({place:?})", l.len(), dir.display());
	l
}
/// Every file of an add-on in the same order each time. Compiled ones too: Python would run them instead of the source.
fn parts(p: &Path) -> Result<Vec<PathBuf>> {
	if p.is_file() {
		return Ok(vec![p.into()]);
	}
	let (mut out, mut dirs) = (Vec::new(), vec![p.to_path_buf()]);
	while let Some(d) = dirs.pop() {
		for e in std::fs::read_dir(&d).with_context(|| d.display().to_string())?.flatten() {
			let q = e.path();
			if q.is_dir() {
				dirs.push(q);
			} else {
				out.push(q);
			}
			if out.len() + dirs.len() > MOST {
				bail!("{} has more than {MOST} files; an add-on is a folder of its own", p.display());
			}
		}
	}
	out.sort();
	Ok(out)
}
pub fn sign(p: &Path) -> u64 {
	let mut h = std::hash::DefaultHasher::new();
	for f in parts(p).unwrap_or_default() {
		let m = f.metadata().ok();
		(f, m.as_ref().map(|m| m.len()), m.and_then(|m| m.modified().ok())).hash(&mut h);
	}
	h.finish()
}
/// SHA-256 of names and contents: whoever allowed one add-on has not allowed another one that looks like it.
pub fn hash(p: &Path) -> Result<String> {
	let mut h = Sha256::new();
	for f in parts(p)? {
		let name = f.strip_prefix(p.parent().unwrap_or(p)).unwrap_or(&f).to_string_lossy().replace('\\', "/");
		let b = std::fs::read(&f).with_context(|| f.display().to_string())?;
		for part in [name.as_bytes(), &b] {
			h.update((part.len() as u64).to_le_bytes());
			h.update(part);
		}
	}
	Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What was read from add-ons by their hashes, so that their commands are there before Python runs.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
	/// of the part of the program that reads them
	pub made_by: String,
	pub list: BTreeMap<String, Arc<Manifest>>,
}

/// The folder `python` that belongs to the program.
pub fn home() -> Option<PathBuf> {
	let exe = std::env::current_exe().ok()?;
	// beside the program, or in the repository it was built in; not any folder further up, which may be anybody's
	let built = exe.ancestors().find(|d| d.file_name().is_some_and(|n| n == "target")).and_then(|d| d.parent());
	[exe.parent(), built].into_iter().flatten().map(|d| d.join("python")).find(|d| d.join("r3d/_host.py").is_file())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn another_content_or_name_is_another_hash() {
		let d = std::env::temp_dir().join(format!("r3d-addon-files-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&d);
		std::fs::create_dir_all(d.join("tool/data")).unwrap();
		std::fs::create_dir_all(d.join("empty")).unwrap();
		std::fs::write(d.join("tool/__init__.py"), "a = 1").unwrap();
		std::fs::write(d.join("tool/data/x.txt"), "1").unwrap();
		std::fs::write(d.join("one.py"), "a = 1").unwrap();
		std::fs::write(d.join("_no.py"), "").unwrap();
		std::fs::write(d.join("two words.py"), "").unwrap();
		let l = find(&d, Place::User);
		assert_eq!(l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["one", "tool"]);
		let h = |n: &str| hash(&d.join(n)).unwrap();
		let (one, tool) = (h("one.py"), h("tool"));
		assert_eq!((one.len(), &one, &tool), (64, &h("one.py"), &h("tool")));
		std::fs::write(d.join("tool/data/x.txt"), "2").unwrap();
		assert_ne!(tool, h("tool"), "a file it reads belongs to it");
		let tool = h("tool");
		std::fs::create_dir_all(d.join("tool/__pycache__")).unwrap();
		std::fs::write(d.join("tool/__pycache__/a.pyc"), "2").unwrap();
		assert_ne!(tool, h("tool"), "Python would run this one");
		std::fs::rename(d.join("one.py"), d.join("other.py")).unwrap();
		assert_ne!(one, h("other.py"));
		std::fs::remove_dir_all(&d).unwrap();
	}
}
