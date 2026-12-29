//! Which keys come from the number block, for systems that cannot be asked for the state of a key: the events of the window
//! system pass through here before eframe sees them, because egui gives both rows of digits the same name.
use anyhow::{Context as _, Result, anyhow};
use eframe::{AppCreator, EframeWinitApplication, NativeOptions, UserEvent};
use egui::Key;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key as Logical, KeyCode, PhysicalKey};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::WindowId;

const KEYS: [Key; 14] = [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9, Key::Period, Key::Slash, Key::Minus, Key::Plus];
/// One bit for each of `KEYS`: whether its last press came from the number block. Not whether it is held, because a short
/// press is over before the frame that reads it.
static LAST: AtomicU32 = AtomicU32::new(0);

/// Whether the last press of this key came from the number block.
pub fn last(k: Key) -> bool {
	KEYS.iter().position(|x| *x == k).is_some_and(|i| LAST.load(Ordering::Relaxed) >> i & 1 != 0)
}
fn on_pad(c: KeyCode) -> Option<Key> {
	use KeyCode::*;
	let pad = [Numpad0, Numpad1, Numpad2, Numpad3, Numpad4, Numpad5, Numpad6, Numpad7, Numpad8, Numpad9, NumpadDecimal, NumpadDivide, NumpadSubtract, NumpadAdd];
	pad.iter().position(|x| *x == c).map(|i| KEYS[i])
}
fn note(c: Option<KeyCode>) {
	match c.and_then(on_pad).and_then(|k| KEYS.iter().position(|x| *x == k)) {
		Some(i) => LAST.fetch_or(1 << i, Ordering::Relaxed),
		// which sign another key gives depends on the layout, but it is none of the number block
		None => LAST.swap(0, Ordering::Relaxed),
	};
}

struct Listen<'a>(EframeWinitApplication<'a>);
impl ApplicationHandler<UserEvent> for Listen<'_> {
	fn window_event(&mut self, l: &ActiveEventLoop, w: WindowId, mut e: WindowEvent) {
		if let WindowEvent::KeyboardInput { event, .. } = &mut e {
			let code = if let PhysicalKey::Code(c) = event.physical_key { Some(c) } else { None };
			if event.state.is_pressed() {
				note(code);
			}
			// the shortcut is `Numpad.` where the key writes a comma, too; what it types into a field stays
			if code == Some(KeyCode::NumpadDecimal) && matches!(&event.logical_key, Logical::Character(c) if c == ",") {
				event.logical_key = Logical::Character(".".into());
			}
		}
		self.0.window_event(l, w, e);
	}
	fn resumed(&mut self, l: &ActiveEventLoop) {
		self.0.resumed(l);
	}
	fn new_events(&mut self, l: &ActiveEventLoop, c: StartCause) {
		self.0.new_events(l, c);
	}
	fn user_event(&mut self, l: &ActiveEventLoop, e: UserEvent) {
		self.0.user_event(l, e);
	}
	fn device_event(&mut self, l: &ActiveEventLoop, d: DeviceId, e: DeviceEvent) {
		self.0.device_event(l, d, e);
	}
	fn about_to_wait(&mut self, l: &ActiveEventLoop) {
		self.0.about_to_wait(l);
	}
	fn suspended(&mut self, l: &ActiveEventLoop) {
		self.0.suspended(l);
	}
	fn exiting(&mut self, l: &ActiveEventLoop) {
		self.0.exiting(l);
	}
	fn memory_warning(&mut self, l: &ActiveEventLoop) {
		self.0.memory_warning(l);
	}
}

/// `eframe::run_native` with an ear for the number block.
pub fn run(name: &str, o: NativeOptions, make: AppCreator<'_>) -> Result<()> {
	// what goes wrong on the way to the first picture stays inside eframe here, so it is kept beside it
	let state = Rc::new(RefCell::new(Err(anyhow!("the system did not open a window"))));
	let out = state.clone();
	let make: AppCreator<'_> = Box::new(move |c| {
		let app = make(c);
		*out.borrow_mut() = app.as_ref().map(|_| ()).map_err(|e| anyhow!("{e}"));
		app
	});
	let mut events = EventLoop::<UserEvent>::with_user_event();
	#[cfg(target_os = "macos")]
	{
		use winit::platform::macos::EventLoopBuilderExtMacOS;
		// Cmd+Q of that menu ends the program without a question about unsaved work; without it the key arrives here
		events.with_default_menu(false);
	}
	let mut events = events.build().context("no connection to the window system")?;
	// declared after the event loop, so that the window is gone before the connection is
	let mut app = Listen(eframe::create_native(name, o, make, &events));
	events.run_app_on_demand(&mut app)?;
	drop(app);
	state.replace(Ok(()))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn the_last_press_counts() {
		note(Some(KeyCode::Numpad1));
		assert!(last(Key::Num1) && !last(Key::Num3) && !last(Key::A));
		note(Some(KeyCode::Digit1));
		assert!(!last(Key::Num1));
		note(Some(KeyCode::NumpadDecimal));
		assert!(last(Key::Period));
		note(None);
		assert!(!last(Key::Period));
	}
}
