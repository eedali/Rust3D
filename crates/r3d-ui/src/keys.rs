//! Shortcuts: `Ctrl+Shift+E`, with a context in front where they belong to one (`edit:E`, `node:Shift+A`).
use egui::{Event, Key, Modifiers, PointerButton};
use r3d_core::Registry;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
	pub key: Key,
	pub mods: Modifiers,
	/// from the number block
	pub pad: bool,
	pub repeat: bool,
}
/// Physical key of scripted presses that stand for the number block; no keyboard has it.
pub const PAD: Key = Key::F35;
/// Key presses of this frame that no text field wants.
pub fn presses(ctx: &egui::Context) -> Vec<Press> {
	if ctx.text_edit_focused() {
		return Vec::new();
	}
	ctx.input(|i| {
		i.events
			.iter()
			.filter_map(|e| match e {
				Event::Key { key, pressed: true, repeat, modifiers, physical_key } => Some(Press { key: *key, mods: *modifiers, pad: pad(*key) || *physical_key == Some(PAD), repeat: *repeat }),
				// the window system turns these into events of their own
				Event::Copy => Some(Press { key: Key::C, mods: Modifiers::COMMAND | Modifiers::CTRL, pad: false, repeat: false }),
				Event::Cut => Some(Press { key: Key::X, mods: Modifiers::COMMAND | Modifiers::CTRL, pad: false, repeat: false }),
				Event::Paste(_) => Some(Press { key: Key::V, mods: Modifiers::COMMAND | Modifiers::CTRL, pad: false, repeat: false }),
				_ => None,
			})
			.collect()
	})
}
/// Whether a digit came from the number block; the interface library does not tell.
#[allow(unsafe_code)]
fn pad(k: Key) -> bool {
	#[cfg(windows)]
	{
		#[link(name = "user32")]
		unsafe extern "system" {
			fn GetKeyState(key: i32) -> i16;
		}
		let vk = match k {
			Key::Num0 => 0x60,
			Key::Num1 => 0x61,
			Key::Num2 => 0x62,
			Key::Num3 => 0x63,
			Key::Num4 => 0x64,
			Key::Num5 => 0x65,
			Key::Num6 => 0x66,
			Key::Num7 => 0x67,
			Key::Num8 => 0x68,
			Key::Num9 => 0x69,
			Key::Period => 0x6e,
			Key::Slash => 0x6f,
			Key::Minus => 0x6d,
			Key::Plus => 0x6b,
			_ => return false,
		};
		// SAFETY: reads the state of a key of this thread's message queue
		unsafe { GetKeyState(vk) < 0 }
	}
	#[cfg(not(windows))]
	false
}
/// The keys held in `Ctrl+Shift+E`, and what comes behind them.
fn held(s: &str) -> Option<(Modifiers, &str)> {
	let mut m = Modifiers::NONE;
	let mut rest = s;
	while let Some((a, b)) = rest.split_once('+').filter(|(a, _)| !a.is_empty()) {
		m |= match a {
			"Ctrl" | "Cmd" => Modifiers::CTRL,
			"Shift" => Modifiers::SHIFT,
			"Alt" => Modifiers::ALT,
			_ => return None,
		};
		rest = b;
	}
	Some((m, rest))
}
/// Shortcuts of the mouse: `Alt+LeftMouse`.
pub fn mouse(s: &str) -> Option<(PointerButton, Modifiers)> {
	let (m, rest) = held(s)?;
	let b = match rest {
		"LeftMouse" => PointerButton::Primary,
		"RightMouse" => PointerButton::Secondary,
		"MiddleMouse" => PointerButton::Middle,
		_ => return None,
	};
	Some((b, m))
}
/// The command a click means in a context.
pub fn clicked(reg: &Registry, b: PointerButton, m: Modifiers, context: &str) -> Option<&'static str> {
	let same = |k: &str| k.split_once(':').filter(|k| k.0 == context).and_then(|k| mouse(k.1)).is_some_and(|(x, n)| x == b && n.shift == m.shift && n.alt == m.alt && n.ctrl == (m.ctrl || m.command));
	reg.iter().find(|c| c.keys.iter().any(|k| same(k))).map(|c| c.id)
}
/// Parse `Ctrl+Shift+E`, `Alt+Numpad1`, `F12`.
pub fn parse(s: &str) -> Option<(Key, Modifiers, bool)> {
	let (m, rest) = held(s)?;
	let (rest, pad) = rest.strip_prefix("Numpad").map_or((rest, false), |r| (r, true));
	let k = match rest {
		"Add" if pad => Key::Plus,
		"Subtract" if pad => Key::Minus,
		"." => Key::Period,
		"," => Key::Comma,
		"/" => Key::Slash,
		"`" => Key::Backtick,
		"-" => Key::Minus,
		"+" => Key::Plus,
		"=" => Key::Equals,
		"[" => Key::OpenBracket,
		"]" => Key::CloseBracket,
		"'" => Key::Quote,
		";" => Key::Semicolon,
		"\\" => Key::Backslash,
		"Del" => Key::Delete,
		"Esc" => Key::Escape,
		"Return" => Key::Enter,
		n => Key::from_name(n)?,
	};
	Some((k, m, pad))
}
fn same(p: &Press, k: (Key, Modifiers, bool)) -> bool {
	let (a, b) = (p.mods, k.1);
	p.key == k.0 && a.shift == b.shift && a.alt == b.alt && (a.ctrl || a.command) == b.ctrl && (!k.2 || p.pad)
}
pub fn is(p: &Press, s: &str) -> bool {
	parse(s).is_some_and(|k| same(p, k))
}
/// The command a key press means, for the contexts that hold now; the first context wins. `fits`: which ones may be meant.
pub fn find(reg: &Registry, p: &Press, contexts: &[&str], fits: &dyn Fn(&r3d_core::Command) -> bool) -> Option<&'static str> {
	// a key of an add-on was asked for by the one who switched it on
	let mut best: Option<((usize, bool), &'static str)> = None;
	for c in reg.iter() {
		for k in &c.keys {
			let (cx, key) = k.split_once(':').filter(|(a, b)| !b.is_empty() && !a.contains('+')).unwrap_or(("", k));
			let rank = (if cx.is_empty() { contexts.len() } else { contexts.iter().position(|x| *x == cx).unwrap_or(usize::MAX) }, c.addon.is_empty());
			if rank.0 != usize::MAX && best.is_none_or(|b| rank < b.0) && is(p, key) && fits(c) {
				best = Some((rank, c.id));
			}
		}
	}
	best.map(|b| b.1)
}
/// Shortcut as shown in menus: without its context.
pub fn shown(keys: &[&str]) -> String {
	let k = keys.first().map(|k| k.split_once(':').filter(|(a, b)| !b.is_empty() && !a.contains('+')).map_or(*k, |x| x.1)).unwrap_or_default();
	let mut s = k.to_string();
	for (a, b) in [("LeftMouse", "Click"), ("RightMouse", "Right Click"), ("MiddleMouse", "Middle Click"), ("NumpadAdd", "Numpad +"), ("NumpadSubtract", "Numpad -")] {
		if s.ends_with(a) {
			s = s.replace(a, crate::i18n::tr(b));
		}
	}
	s
}
pub fn button_down(ctx: &egui::Context, b: PointerButton) -> bool {
	ctx.input(|i| i.pointer.button_down(b))
}
/// The press a text like `Ctrl+B` stands for.
pub fn press(s: &str) -> Option<Press> {
	parse(s).map(|(key, mods, pad)| Press { key, mods: if mods.ctrl { mods | Modifiers::COMMAND } else { mods }, pad, repeat: false })
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn keys_and_clicks_are_understood() {
		assert_eq!(parse("Ctrl+NumpadAdd"), Some((Key::Plus, Modifiers::CTRL, true)));
		assert_eq!(parse("Ctrl+NumpadSubtract"), Some((Key::Minus, Modifiers::CTRL, true)));
		assert_eq!(parse("Ctrl++"), Some((Key::Plus, Modifiers::CTRL, false)));
		assert_eq!(mouse("Ctrl+Alt+LeftMouse"), Some((PointerButton::Primary, Modifiers::CTRL | Modifiers::ALT)));
		assert_eq!((parse("Alt+LeftMouse"), mouse("Alt+L")), (None, None));
		assert_eq!(shown(&["edit:Alt+LeftMouse"]), "Alt+Click");
	}
}
