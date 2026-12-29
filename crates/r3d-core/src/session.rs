//! A session: one open document with undo, mode, services and the command registry.
use crate::command::{Registry, Undo};
use crate::undo::{Packed, Tracks};
use crate::{DataKind, Document, Id, Mesh, Object, ReflectEnum, Scene, file};
use anyhow::{Result, anyhow};
use rustc_hash::FxHashMap;
use serde_json::Value as Json;
use std::any::{Any, TypeId};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Mode {
	#[default]
	Object,
	Edit,
	Pose,
	Sculpt,
	WeightPaint,
	VertexPaint,
	TexturePaint,
	Draw,
	ParticleEdit,
}

type FrameHook = fn(&mut Document);
static FRAME_HOOK: parking_lot::RwLock<Option<FrameHook>> = parking_lot::RwLock::new(None);
/// Called after the playhead moved: the animation crate writes the animated values of the new frame into the document,
/// so that properties read, and transforms start from, what is on the screen.
pub fn register_frame_hook(f: FrameHook) {
	*FRAME_HOOK.write() = Some(f);
}
static CHANGE_HOOKS: parking_lot::RwLock<Vec<FrameHook>> = parking_lot::RwLock::new(Vec::new());
/// Called after a command changed the document: properties that follow others (drivers) are brought up to date.
pub fn register_change_hook(f: FrameHook) {
	let mut l = CHANGE_HOOKS.write();
	if !l.iter().any(|h| *h as usize == f as usize) {
		l.push(f);
	}
}

type EventHook = fn(&mut Session, &str);
static EVENT_HOOK: parking_lot::RwLock<Option<EventHook>> = parking_lot::RwLock::new(None);
/// Called when a project was opened or begun (`load`), written (`save`), the playhead moved by a command (`frame`), and
/// a picture was rendered (`render_done`): add-ons listen to it.
pub fn register_event_hook(f: EventHook) {
	*EVENT_HOOK.write() = Some(f);
}

struct Step {
	label: String,
	doc: Packed,
	mode: Mode,
}

/// One command that ran, for the info log and for copying work into scripts.
#[derive(Clone, Debug)]
pub struct Logged {
	pub id: String,
	pub params: Json,
	pub error: Option<String>,
}

/// How many automatic saves are kept.
const AUTOSAVES: usize = 20;

/// The folder of this program for things of its own: automatic saves, the crash log.
pub fn data_dir() -> Option<PathBuf> {
	let v = |n: &str| std::env::var_os(n).filter(|x| !x.is_empty()).map(PathBuf::from);
	if let Some(d) = v("R3D_DATA") {
		return Some(d);
	}
	v("LOCALAPPDATA").or_else(|| v("XDG_DATA_HOME")).or_else(|| v("HOME").map(|h| h.join(".local/share"))).map(|d| d.join(crate::APP_NAME))
}

/// The file others start this program with. An AppImage is unpacked in another place every time: there it is the image.
pub fn program() -> std::io::Result<PathBuf> {
	let v = |k: &str| std::env::var_os(k).filter(|p| !p.is_empty()).map(PathBuf::from);
	let own = std::env::current_exe()?;
	let image = v("APPIMAGE").filter(|_| v("APPDIR").is_none_or(|d| unpacked_in(&own, &d)));
	Ok(image.unwrap_or(own))
}
/// A terminal or an editor that is an AppImage itself hands its own name down to what it starts.
fn unpacked_in(program: &Path, dir: &Path) -> bool {
	program.starts_with(dir) || dir.canonicalize().is_ok_and(|d| program.starts_with(d))
}
/// Files named `name-process.r3d`, newest first.
fn autosaves(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
	let ours = |p: &Path| p.extension().is_some_and(|e| e == "r3d") && p.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit_once('-')).is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
	let mut l: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| ours(&e.path())).filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?))).collect();
	l.sort_by_key(|x| std::cmp::Reverse(x.1));
	l
}

pub struct Session {
	pub doc: Document,
	pub mode: Mode,
	pub path: Option<PathBuf>,
	pub reg: Arc<Registry>,
	pub log: Vec<Logged>,
	pub undo_limit: usize,
	/// how many projects were opened or begun in it
	pub opened: u32,
	/// an agent asks for what runs just now: some decisions are a person's
	pub agent: bool,
	/// objects copied with `object.copy`
	pub clipboard: Option<Document>,
	undo: Vec<Step>,
	redo: Vec<Step>,
	pub(crate) tracks: Tracks,
	depth: u32,
	saved: u64,
	ext: FxHashMap<TypeId, Box<dyn Any + Send>>,
	autosave_dir: Option<PathBuf>,
	autosaved: (Instant, u64),
}

impl Session {
	pub fn new(reg: Arc<Registry>) -> Self {
		let doc = Document::new();
		let saved = doc.stamp();
		Session {
			doc,
			mode: Mode::Object,
			path: None,
			reg,
			log: Vec::new(),
			undo_limit: 200,
			opened: 0,
			agent: false,
			clipboard: None,
			undo: Vec::new(),
			redo: Vec::new(),
			tracks: Tracks::default(),
			depth: 0,
			saved,
			ext: FxHashMap::default(),
			autosave_dir: None,
			autosaved: (Instant::now(), saved),
		}
	}
	/// Services and caches of other crates: the GPU, render jobs, edit meshes.
	pub fn ext<T: Any + Send + Default>(&mut self) -> &mut T {
		self.ext.entry(TypeId::of::<T>()).or_insert_with(|| Box::<T>::default()).downcast_mut().unwrap()
	}
	pub fn ext_opt<T: Any + Send>(&self) -> Option<&T> {
		self.ext.get(&TypeId::of::<T>())?.downcast_ref()
	}
	pub fn ext_mut<T: Any + Send>(&mut self) -> Option<&mut T> {
		self.ext.get_mut(&TypeId::of::<T>())?.downcast_mut()
	}
	pub fn set_ext<T: Any + Send>(&mut self, t: T) {
		self.ext.insert(TypeId::of::<T>(), Box::new(t));
	}

	/// Run a command. On failure the document is put back exactly as it was.
	pub fn run(&mut self, id: &str, params: Json) -> Result<Json> {
		let reg = self.reg.clone();
		let c = reg.get(id).ok_or_else(|| {
			let near: Vec<_> = reg.search(id.rsplit('.').next().unwrap_or(id)).iter().take(5).map(|c| c.id).collect();
			anyhow!("no command '{id}'{}", if near.is_empty() { String::new() } else { format!("; did you mean {}?", near.join(", ")) })
		})?;
		let outer = self.depth == 0;
		let before = (self.doc.clone(), self.mode);
		self.depth += 1;
		let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.call(self, params.clone()))).unwrap_or_else(|p| {
			let m = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
			Err(anyhow!("internal error in {id}: {m}"))
		});
		self.depth -= 1;
		if r.is_ok() && c.undo == Undo::Step && self.doc.stamp() != before.0.stamp() {
			CHANGE_HOOKS.read().iter().for_each(|h| h(&mut self.doc));
		}
		if r.is_err() && c.undo == Undo::Step {
			self.doc = before.0;
			self.mode = before.1;
		} else if outer && c.undo == Undo::Step && self.doc.stamp() != before.0.stamp() {
			self.push(c.label, before.0, before.1);
		}
		if outer {
			self.log.push(Logged { id: id.into(), params, error: r.as_ref().err().map(|e| format!("{e:#}")) });
			if self.log.len() > 5000 {
				self.log.drain(..1000);
			}
		}
		r
	}
	/// Run a command as a part of something larger: no undo step and no entry in the log.
	pub fn quiet(&mut self, id: &str, params: Json) -> Result<Json> {
		self.depth += 1;
		let r = self.run(id, params);
		self.depth -= 1;
		r
	}
	/// Several commands as one undo step; the first failure takes all of them back.
	pub fn batch(&mut self, label: &str, list: Vec<(String, Json)>) -> Result<Vec<Json>> {
		let before = (self.doc.clone(), self.mode);
		self.depth += 1;
		let mut out = Vec::new();
		let mut fail = None;
		for (i, (id, p)) in list.into_iter().enumerate() {
			match self.run(&id, p.clone()) {
				Ok(v) => {
					out.push(v);
					self.log.push(Logged { id, params: p, error: None });
				}
				Err(e) => {
					fail = Some(e.context(format!("command {} of the batch, {id}; nothing was changed", i + 1)));
					break;
				}
			}
		}
		self.depth -= 1;
		if let Some(e) = fail {
			self.doc = before.0;
			self.mode = before.1;
			return Err(e);
		}
		if self.depth == 0 && self.doc.stamp() != before.0.stamp() {
			self.push(label, before.0, before.1);
		}
		Ok(out)
	}
	fn push(&mut self, label: &str, doc: Document, mode: Mode) {
		self.redo.clear();
		let doc = self.tracks.keep(doc, &self.doc, &mut self.undo.iter_mut().map(|s| &mut s.doc).collect::<Vec<_>>());
		self.undo.push(Step { label: label.into(), doc, mode });
		if self.undo.len() > self.undo_limit {
			self.undo.remove(0);
		}
		self.tracks.trim(self.undo.iter().map(|s| &s.doc));
	}
	/// Take back everything since there were `steps` undo steps.
	pub fn rewind(&mut self, steps: usize, before: (Document, Mode)) {
		self.undo.truncate(steps);
		self.restore(before);
	}
	/// Make one step of everything since there were `steps` undo steps.
	pub fn merge(&mut self, steps: usize, label: &str, before: (Document, Mode)) {
		if self.undo.len() > steps {
			self.undo.truncate(steps);
			self.push(label, before.0, before.1);
		}
	}
	/// Direct edits (dragging a slider, a modal tool): take `snapshot`, write freely, then `commit` or `restore`.
	pub fn snapshot(&self) -> (Document, Mode) {
		(self.doc.clone(), self.mode)
	}
	pub fn commit(&mut self, label: &str, before: (Document, Mode)) {
		if self.doc.stamp() != before.0.stamp() {
			self.push(label, before.0, before.1);
		}
	}
	pub fn restore(&mut self, before: (Document, Mode)) {
		self.doc = before.0;
		self.mode = before.1;
	}
	pub fn undo(&mut self) -> Option<String> {
		let s = self.undo.pop()?;
		// playback position is not an edit: keep it
		let (at, dir) = ((self.doc.scene, self.doc.active_scene().frame), self.doc.dir.clone());
		let now = Step { label: s.label.clone(), doc: self.tracks.pack(std::mem::take(&mut self.doc)), mode: std::mem::replace(&mut self.mode, s.mode) };
		self.doc = self.tracks.unpack(s.doc);
		self.doc.dir = dir;
		self.redo.push(now);
		self.keep_frame(at);
		Some(s.label)
	}
	pub fn redo(&mut self) -> Option<String> {
		let s = self.redo.pop()?;
		let (at, dir) = ((self.doc.scene, self.doc.active_scene().frame), self.doc.dir.clone());
		let now = Step { label: s.label.clone(), doc: self.tracks.pack(std::mem::take(&mut self.doc)), mode: std::mem::replace(&mut self.mode, s.mode) };
		self.doc = self.tracks.unpack(s.doc);
		self.doc.dir = dir;
		self.undo.push(now);
		self.keep_frame(at);
		Some(s.label)
	}
	/// Every scene has its own playhead.
	fn keep_frame(&mut self, (scene, f): (Id<Scene>, f64)) {
		if self.doc.scene == scene && self.doc.active_scene().frame != f {
			self.go_to_frame(f);
		}
	}
	/// Move the playhead and bring animated properties to their values there. Playback only needs to set the frame.
	pub fn go_to_frame(&mut self, f: f64) {
		self.doc.active_scene_mut().frame = f;
		if let Some(h) = *FRAME_HOOK.read() {
			h(&mut self.doc);
		}
	}
	/// Tell those who listen, see `register_event_hook`.
	pub fn event(&mut self, name: &str) {
		let h = *EVENT_HOOK.read();
		if let Some(h) = h {
			h(self, name);
		}
	}
	/// Labels of the undo steps, oldest first, and of the redo steps, next first.
	pub fn history(&self) -> (Vec<String>, Vec<String>) {
		(self.undo.iter().map(|s| s.label.clone()).collect(), self.redo.iter().rev().map(|s| s.label.clone()).collect())
	}

	pub fn dirty(&self) -> bool {
		self.doc.stamp() != self.saved
	}
	pub fn mark_saved(&mut self) {
		self.saved = self.doc.stamp();
	}
	/// Replace the document (new, open); clears undo.
	pub fn reset(&mut self, doc: Document, path: Option<PathBuf>) {
		self.doc = doc;
		self.mode = Mode::Object;
		self.path = path;
		self.undo.clear();
		self.redo.clear();
		self.tracks = Tracks::default();
		self.mark_saved();
		self.opened += 1;
		self.event("load");
	}
	pub fn open(&mut self, path: &Path) -> Result<()> {
		let mut doc = file::load(path)?;
		crate::library::refresh(&mut doc, false).iter().for_each(|p| log::warn!("{p}"));
		self.reset(doc, Some(path.to_path_buf()));
		Ok(())
	}
	pub fn save(&mut self, path: &Path) -> Result<()> {
		file::save(&self.doc, path)?;
		self.path = Some(path.to_path_buf());
		self.doc.dir = path.parent().map(Into::into);
		self.mark_saved();
		self.event("save");
		Ok(())
	}
	pub fn set_autosave(&mut self, dir: Option<PathBuf>) {
		self.autosave_dir = dir;
	}
	/// Call now and then: writes a recovery copy when there is unsaved work older than two minutes.
	pub fn autosave(&mut self) -> Option<PathBuf> {
		let dir = self.autosave_dir.clone()?;
		if self.autosaved.0.elapsed().as_secs() < 120 || self.autosaved.1 == self.doc.stamp() || !self.dirty() {
			return None;
		}
		self.autosaved = (Instant::now(), self.doc.stamp());
		match self.write_autosave(&dir) {
			Ok(p) => Some(p),
			Err(e) => {
				log::warn!("autosave: {e:#}");
				None
			}
		}
	}
	/// The copy itself, a note of the file it belongs to, and no more than `AUTOSAVES` of them in the folder.
	pub fn write_autosave(&self, dir: &Path) -> Result<PathBuf> {
		let name = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or("untitled".into());
		let p = dir.join(format!("{name}-{}.r3d", std::process::id()));
		std::fs::create_dir_all(dir)?;
		file::save(&self.doc, &p)?;
		match &self.path {
			Some(of) => std::fs::write(p.with_extension("from"), std::path::absolute(of)?.to_string_lossy().as_bytes())?,
			None => drop(std::fs::remove_file(p.with_extension("from"))),
		}
		for (old, _) in autosaves(dir).into_iter().skip(AUTOSAVES) {
			let _ = std::fs::remove_file(old.with_extension("from"));
			let _ = std::fs::remove_file(old);
		}
		Ok(p)
	}
	/// Automatic saves, newest first.
	pub fn autosaves(&self) -> Vec<(PathBuf, std::time::SystemTime)> {
		self.autosave_dir.clone().or_else(|| data_dir().map(|d| d.join("autosave"))).map(|d| autosaves(&d)).unwrap_or_default()
	}
	/// Open an automatic save as the unsaved state of the file it was made from: saving writes to that file.
	pub fn recover(&mut self, path: &Path) -> Result<()> {
		let mut doc = file::load(path)?;
		let of = std::fs::read_to_string(path.with_extension("from")).ok().map(PathBuf::from);
		doc.dir = of.as_ref().and_then(|p| p.parent()).map(Into::into);
		self.reset(doc, of);
		self.saved = u64::MAX;
		Ok(())
	}

	/// Expand `//name` relative to the project file.
	pub fn abs_path(&self, p: &str) -> PathBuf {
		match p.strip_prefix("//") {
			Some(r) => self.path.as_ref().and_then(|x| x.parent()).map(|d| d.join(r)).unwrap_or_else(|| PathBuf::from(r)),
			None => PathBuf::from(p),
		}
	}
	pub fn active(&self) -> Result<Id<Object>> {
		self.doc.active().ok_or_else(|| anyhow!("no active object"))
	}
	/// Object by name, or the active one when the name is empty.
	pub fn object(&self, name: &str) -> Result<Id<Object>> {
		if name.is_empty() { self.active() } else { self.doc.find(name).ok_or_else(|| self.doc.missing(DataKind::Object, name)) }
	}
	pub fn active_mesh(&self) -> Result<(Id<Object>, Id<Mesh>)> {
		let o = self.active()?;
		let m = self.doc.objects.get(o).and_then(|x| x.data_id::<Mesh>()).ok_or_else(|| anyhow!("the active object is not a mesh"))?;
		Ok((o, m))
	}
	/// Objects a command works on: named ones, else the selection, else the active object.
	pub fn targets(&self, names: &[String]) -> Result<Vec<Id<Object>>> {
		if !names.is_empty() {
			let (mut l, mut seen) = (Vec::with_capacity(names.len()), rustc_hash::FxHashSet::default());
			for n in names {
				let o = self.object(n)?;
				// nothing is done twice to one that is named twice
				if seen.insert(o) {
					l.push(o);
				}
			}
			return Ok(l);
		}
		let s = self.doc.selected();
		if !s.is_empty() {
			return Ok(s);
		}
		self.active().map(|a| vec![a]).map_err(|_| anyhow!("nothing is selected"))
	}
}

#[cfg(test)]
mod tests {
	use super::unpacked_in;
	use std::path::Path;
	/// The image is what this program was unpacked from, not the image of the terminal it was started in.
	#[test]
	fn an_image_is_ours_when_the_program_lies_in_it() {
		assert!(unpacked_in(Path::new("/tmp/.mount_Rust3D1/usr/bin/r3d"), Path::new("/tmp/.mount_Rust3D1")));
		assert!(!unpacked_in(Path::new("/usr/bin/r3d"), Path::new("/tmp/.mount_Terminal")));
		assert!(!unpacked_in(Path::new("/tmp/.mount_Rust3D12/r3d"), Path::new("/tmp/.mount_Rust3D1")));
	}
}
