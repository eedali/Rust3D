//! Puts the icon into the program file on Windows, so that Explorer and the taskbar show it. A resource file is small
//! enough to write here; the linker takes it as it is.
use std::path::PathBuf;

const ICON: &str = "icon.ico";

fn main() {
	println!("cargo:rerun-if-changed={ICON}");
	println!("cargo:rerun-if-changed=build.rs");
	let is = |k: &str, v: &str| std::env::var(k).is_ok_and(|x| x == v);
	if !is("CARGO_CFG_TARGET_OS", "windows") || !is("CARGO_CFG_TARGET_ENV", "msvc") {
		return;
	}
	let ico = std::fs::read(ICON).expect("the icon");
	let out = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("icon.res");
	std::fs::write(&out, resources(&ico)).expect("the resource file");
	println!("cargo:rustc-link-arg-bins={}", out.display());
}
/// The pictures of an .ico file one by one, then the list of them.
fn resources(ico: &[u8]) -> Vec<u8> {
	const PICTURE: u16 = 3;
	const LIST: u16 = 14;
	let mut out = Vec::new();
	resource(&mut out, 0, 0, &[]);
	let n = u16::from_le_bytes([ico[4], ico[5]]);
	let mut list = ico[..6].to_vec();
	for i in 0..n {
		// 16 bytes for each: what it looks like, its length, where it lies
		let e = &ico[6 + 16 * i as usize..][..16];
		let at = |k: usize| u32::from_le_bytes(e[k..k + 4].try_into().expect("four bytes")) as usize;
		resource(&mut out, PICTURE, i + 1, &ico[at(12)..][..at(8)]);
		list.extend(&e[..12]);
		list.extend((i + 1).to_le_bytes());
	}
	resource(&mut out, LIST, 1, &list);
	out
}
fn resource(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
	out.extend((data.len() as u32).to_le_bytes());
	out.extend(32u32.to_le_bytes());
	for id in [kind, name] {
		out.extend(0xffffu16.to_le_bytes());
		out.extend(id.to_le_bytes());
	}
	// version of the data, how it is loaded, language, two versions of its maker
	out.extend(0u32.to_le_bytes());
	out.extend(if kind == 0 { 0u16 } else { 0x1010 }.to_le_bytes());
	out.extend([0; 10]);
	out.extend(data);
	out.resize(out.len().next_multiple_of(4), 0);
}
