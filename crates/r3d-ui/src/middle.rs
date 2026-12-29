//! Alt and the right button as the middle one, for hands and mice that have none within reach. What the window hears is
//! changed before anything looks at it, so every editor moves its view with it as with the middle button itself.
use egui::{Event, Modifiers, PointerButton};

#[derive(Default)]
pub struct AltRight {
	/// the keys as they are held in truth
	mods: Modifiers,
	/// the right button is down and stands for the middle one
	down: bool,
}
impl AltRight {
	pub fn change(&mut self, on: bool, events: &mut Vec<Event>) {
		let without = |m: Modifiers| Modifiers { alt: false, ..m };
		let mut out = Vec::with_capacity(events.len() + 1);
		for e in events.drain(..) {
			match e {
				Event::ModifiersChanged(m) => {
					self.mods = m;
					out.push(Event::ModifiersChanged(if self.down { without(m) } else { m }));
				}
				Event::PointerButton { pos, button: PointerButton::Secondary, pressed: true, modifiers } if on && modifiers.alt => {
					(self.down, self.mods) = (true, modifiers);
					// Alt has done its work: with the middle button it means something else in some editors
					out.push(Event::ModifiersChanged(without(modifiers)));
					out.push(Event::PointerButton { pos, button: PointerButton::Middle, pressed: true, modifiers: without(modifiers) });
				}
				Event::PointerButton { pos, button: PointerButton::Secondary, pressed: false, modifiers } if self.down => {
					self.down = false;
					out.push(Event::PointerButton { pos, button: PointerButton::Middle, pressed: false, modifiers: without(modifiers) });
					out.push(Event::ModifiersChanged(self.mods));
				}
				e => {
					if e == Event::WindowFocused(false) {
						*self = Self::default();
					}
					out.push(e);
				}
			}
		}
		*events = out;
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn button(button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
		Event::PointerButton { pos: Default::default(), button, pressed, modifiers }
	}
	fn heard(a: &mut AltRight, on: bool, e: Event) -> Vec<Event> {
		let mut l = vec![e];
		a.change(on, &mut l);
		l
	}
	#[test]
	fn alt_and_right_are_the_middle_button() {
		use PointerButton::{Middle, Secondary};
		let (none, alt, both) = (Modifiers::NONE, Modifiers::ALT, Modifiers::ALT | Modifiers::SHIFT);
		let mut a = AltRight::default();
		// switched off, or without Alt, nothing changes
		for (on, m) in [(false, alt), (true, none)] {
			assert_eq!(heard(&mut a, on, button(Secondary, true, m)), [button(Secondary, true, m)]);
			assert_eq!(heard(&mut a, on, button(Secondary, false, m)), [button(Secondary, false, m)]);
		}
		heard(&mut a, true, Event::ModifiersChanged(both));
		assert_eq!(heard(&mut a, true, button(Secondary, true, both)), [Event::ModifiersChanged(Modifiers::SHIFT), button(Middle, true, Modifiers::SHIFT)]);
		// Alt let go first: the button that comes up is still the one that went down
		assert_eq!(heard(&mut a, true, Event::ModifiersChanged(none)), [Event::ModifiersChanged(none)]);
		assert_eq!(heard(&mut a, true, button(Secondary, false, none)), [button(Middle, false, none), Event::ModifiersChanged(none)]);
		// and Alt that is still held is there again afterwards
		heard(&mut a, true, button(Secondary, true, alt));
		assert_eq!(heard(&mut a, true, button(Secondary, false, alt)), [button(Middle, false, none), Event::ModifiersChanged(alt)]);
	}
}
