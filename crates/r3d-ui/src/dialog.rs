//! The system's windows for choosing files and for asking. Where the interface runs without a window nobody could answer
//! them: there an answer is put down beforehand, and without one they are as good as cancelled.
use std::cell::RefCell;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Quiet {
	pub answer: Vec<PathBuf>,
	/// what was asked, for tests
	pub asked: Vec<String>,
}
thread_local! {
	static QUIET: RefCell<Option<Quiet>> = const { RefCell::new(None) };
}
/// From now on nothing opens on this thread.
pub fn hush(answer: Vec<PathBuf>) {
	QUIET.with(|q| q.borrow_mut().get_or_insert_default().answer = answer);
}
pub fn asked() -> Vec<String> {
	QUIET.with(|q| q.borrow_mut().as_mut().map(|q| std::mem::take(&mut q.asked)).unwrap_or_default())
}
/// None when there is somebody to ask.
fn quiet(what: String) -> Option<Vec<PathBuf>> {
	QUIET.with(|q| {
		let mut q = q.borrow_mut();
		let q = q.as_mut()?;
		q.asked.push(what);
		Some(std::mem::take(&mut q.answer))
	})
}

pub struct Files {
	title: String,
	d: rfd::FileDialog,
}
impl Files {
	pub fn new(title: &str) -> Files {
		Files { title: title.into(), d: rfd::FileDialog::new().set_title(title) }
	}
	pub fn filter(mut self, name: &str, ends: &[&str]) -> Self {
		self.d = self.d.add_filter(name, ends);
		self
	}
	pub fn directory(mut self, p: &Path) -> Self {
		self.d = self.d.set_directory(p);
		self
	}
	pub fn name(mut self, n: impl Into<String>) -> Self {
		self.d = self.d.set_file_name(n);
		self
	}
	pub fn open(self) -> Option<PathBuf> {
		quiet(self.title).map_or_else(|| self.d.pick_file(), |l| l.into_iter().next())
	}
	pub fn open_many(self) -> Option<Vec<PathBuf>> {
		quiet(self.title).map_or_else(|| self.d.pick_files(), |l| (!l.is_empty()).then_some(l))
	}
	pub fn save(self) -> Option<PathBuf> {
		quiet(self.title).map_or_else(|| self.d.save_file(), |l| l.into_iter().next())
	}
	pub fn folder(self) -> Option<PathBuf> {
		quiet(self.title).map_or_else(|| self.d.pick_folder(), |l| l.into_iter().next())
	}
}
/// Yes, no, or never mind.
pub fn ask(text: &str) -> Option<bool> {
	use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
	if quiet(text.into()).is_some() {
		return Some(false);
	}
	match MessageDialog::new().set_level(MessageLevel::Warning).set_title(r3d_core::APP_NAME).set_description(text).set_buttons(MessageButtons::YesNoCancel).show() {
		MessageDialogResult::Yes => Some(true),
		MessageDialogResult::No => Some(false),
		_ => None,
	}
}
