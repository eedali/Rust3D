//! Files opened with a double click in the Finder. macOS does not hand them over when it starts the program: it sends a message,
//! also to one that runs already, and winit keeps nothing of it.
#![allow(unsafe_code)]
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{AnyThread, define_class, msg_send, sel};
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSAppleEventManagerWillProcessFirstEventNotification, NSNotification, NSNotificationCenter};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::ptr::NonNull;

/// Files nobody has opened yet, and the window that has to wake up for the next one.
static WAITING: Mutex<(Vec<PathBuf>, Option<egui::Context>)> = Mutex::new((Vec::new(), None));

/// `kCoreEventClass`, `kAEOpenDocuments` and `keyDirectObject`
const CORE: u32 = u32::from_be_bytes(*b"aevt");
const OPEN: u32 = u32::from_be_bytes(*b"odoc");
const DIRECT: u32 = u32::from_be_bytes(*b"----");

define_class!(
	// SAFETY: NSObject asks nothing of those that are made from it
	#[unsafe(super(NSObject))]
	#[name = "Rust3DFinder"]
	struct Finder;
	impl Finder {
		#[unsafe(method(open:reply:))]
		fn open(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
			// SAFETY: takes the four letters of a parameter
			let list: Option<Retained<NSAppleEventDescriptor>> = unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT] };
			if let Some(l) = list {
				come(files(&l));
			}
		}
	}
);

/// The files a message names. They are counted from 1.
fn files(l: &NSAppleEventDescriptor) -> Vec<PathBuf> {
	(1..=l.numberOfItems()).filter_map(|i| l.descriptorAtIndex(i)?.fileURLValue()?.to_file_path()).collect()
}
fn come(l: Vec<PathBuf>) {
	let mut w = WAITING.lock();
	w.0.extend(l);
	let window = w.1.clone();
	drop(w);
	if let Some(c) = window {
		c.request_repaint();
	}
}

/// Listen from now on. Called before the program meets the system: the file it was started with comes before the first window.
pub fn listen() {
	let ready = RcBlock::new(|_: NonNull<NSNotification>| {
		// SAFETY: a plain object without anything of its own
		let ear: Retained<Finder> = unsafe { msg_send![Finder::alloc(), init] };
		let m = NSAppleEventManager::sharedAppleEventManager();
		let to: &AnyObject = &ear;
		// SAFETY: the method takes two descriptors, as handlers do
		let () = unsafe { msg_send![&m, setEventHandler: to, andSelector: sel!(open:reply:), forEventClass: CORE, andEventID: OPEN] };
		// it is not kept there, and it is needed until the end
		std::mem::forget(ear);
	});
	// not at once: the system puts its own answer in place on the way, and that one only says that it cannot open such files
	// SAFETY: the block takes a notification, and those of the program itself come in the main thread
	let kept = unsafe { NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSAppleEventManagerWillProcessFirstEventNotification), None, None, &ready) };
	std::mem::forget(kept);
}
/// Files that have come since the last time; the window is woken up for the next ones.
pub fn come_in(c: &egui::Context) -> Vec<PathBuf> {
	let mut w = WAITING.lock();
	if w.1.is_none() {
		w.1 = Some(c.clone());
	}
	std::mem::take(&mut w.0)
}

#[cfg(test)]
mod tests {
	use super::*;
	use objc2_foundation::NSURL;
	#[test]
	fn a_message_names_its_files() {
		let l = NSAppleEventDescriptor::listDescriptor();
		for (i, p) in ["/tmp/a b.r3d", "/tmp/漢字.r3d"].iter().enumerate() {
			l.insertDescriptor_atIndex(&NSAppleEventDescriptor::descriptorWithFileURL(&NSURL::from_file_path(p).unwrap()), i as isize + 1);
		}
		assert_eq!(files(&l), [PathBuf::from("/tmp/a b.r3d"), PathBuf::from("/tmp/漢字.r3d")]);
		assert!(files(&NSAppleEventDescriptor::listDescriptor()).is_empty());
	}
}
