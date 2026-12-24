//! The look of finished films hangs on the code these graphs produce: it must not change by accident.
use r3d_core::Document;
use r3d_nodes::shader::{self, Options};
use std::fmt::Write;

fn text() -> String {
	r3d_nodes::init();
	let doc = Document::new();
	let mut out = String::new();
	for name in shader::watch_finishes() {
		for mm in [1.0f32, 0.1] {
			let m = shader::finish_material(name, mm).unwrap();
			for inline in [true, false] {
				let p = shader::compile(&doc, &m.nodes, Options { inline, blend: false }, false);
				let _ = writeln!(out, "=== {name} mm={mm} inline={inline} uses={} edge={:?} libs={:?}\n{}params {:?}\n{:?}", p.uses, p.edge_radius, p.libs, p.code, p.params, p.errors);
			}
		}
		let m = shader::finish_material(name, 1.0).unwrap();
		let p = shader::compile(&doc, &m.nodes, Options::default(), false);
		let _ = writeln!(out, "--- library of {name}\n{}", shader::library(p.libs).unwrap());
	}
	out
}

#[test]
fn finishes_keep_their_code() {
	let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/finishes.snap");
	let now = text();
	if std::env::var_os("R3D_BLESS").is_some() {
		std::fs::write(path, &now).unwrap();
	}
	let old = std::fs::read_to_string(path).unwrap().replace('\r', "");
	if let Some((i, (a, b))) = old.lines().zip(now.lines()).enumerate().find(|(_, (a, b))| a != b) {
		panic!("line {}:\n  was {a}\n  now {b}", i + 1);
	}
	assert_eq!(old.len(), now.len());
}
