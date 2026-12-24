//! Compositor graphs of .blend files, worked out here and by the reference. The files come from tools/blend_comp.py, which also
//! compares many more of them.
use exr::prelude::{ReadChannels, ReadLayers, read};
use r3d_comp::comp::{Comp, Inputs, Want};
use r3d_core::{Document, Registry, Session, Value};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

type Px = [f32; 4];
fn data(name: &str) -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}
fn open(name: &str) -> (Document, Vec<String>) {
	r3d_nodes::init();
	r3d_comp::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_io::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let v = s.run("file.import", json!({ "path": data(name) })).unwrap();
	(s.doc.clone(), v["notes"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect())
}
/// Pixels of a picture the reference made, top row first.
fn theirs(name: &str) -> (usize, usize, Vec<Px>) {
	let i = read().no_deep_data().largest_resolution_level().rgba_channels(|s, _| (s.width(), vec![[0.0f32; 4]; s.width() * s.height()]), |v: &mut (usize, Vec<Px>), p, (r, g, b, a): (f32, f32, f32, f32)| v.1[p.y() * v.0 + p.x()] = [r, g, b, a]).first_valid_layer().all_attributes().from_file(data(name)).unwrap();
	let (w, v) = i.layer_data.channel_data.pixels;
	(w, v.len() / w, v)
}
/// Mean and largest difference of the visible part.
fn apart(doc: &Document, c: &Comp, picture: &str) -> (f32, f32) {
	let (w, h, a) = theirs(picture);
	let none = Default::default();
	let o = c.run(&doc.active_scene().compositor, &Inputs { precise: true, ..Inputs::new(doc, (w as u32, h as u32), &none) }, &Want::composite()).unwrap();
	assert!(o.notes.iter().all(|n| !n.error), "{:?}", o.notes.iter().map(|n| (&n.node, &n.text)).collect::<Vec<_>>());
	let b = c.read(&o.composite.unwrap()).unwrap();
	assert_eq!(a.len(), b.len());
	let d: Vec<f32> = a.iter().zip(&b).flat_map(|(a, b)| (0..4).map(move |i| (a[i].clamp(0.0, 1.0) - b[i].clamp(0.0, 1.0)).abs())).collect();
	(d.iter().sum::<f32>() / d.len() as f32, d.iter().copied().fold(0.0, f32::max))
}
#[test]
fn graphs_look_as_in_the_reference() {
	let Ok(gpu) = r3d_gpu::Gpu::shared() else { return };
	let c = Comp::new(gpu);
	// groups in groups, ramps, curves, blurs, moved pictures, ranges; one of 5.2 and one of 4.2, where settings were kept elsewhere
	for (name, mean) in [("comp5", 1e-3), ("comp4", 1e-3)] {
		let (doc, notes) = open(&format!("{name}.blend"));
		assert_eq!(notes, Vec::<String>::new(), "{name}");
		let (m, most) = apart(&doc, &c, &format!("{name}.exr"));
		println!("{name}: {m} {most}");
		assert!(m < mean, "{name}: {m} {most}");
	}
}
#[test]
fn pictures_to_be_written_are_kept() {
	for (name, slots, format, path) in [("comp5", vec!["Beauty", "Far"], "exr_multilayer", "//out/all"), ("comp4", vec!["beauty"], "exr", "//out/")] {
		let (doc, _) = open(&format!("{name}.blend"));
		let t = &doc.active_scene().compositor;
		let n = t.by_kind("file_output").unwrap();
		let Value::List(s) = &n.params["slots"] else { panic!("no list") };
		let s: Vec<&str> = s.iter().map(|s| if let Value::List(s) = s { s[0].as_str().unwrap() } else { panic!("{s:?}") }).collect();
		assert_eq!(s, slots);
		assert_eq!((n.params["format"].as_str(), n.params["path"].as_str()), (Some(format), Some(path)));
		assert_eq!(t.links.iter().filter(|l| l.to == n.id).count(), slots.len());
	}
}
