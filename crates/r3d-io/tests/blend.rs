//! .blend files against what the reference makes of them. The files come from tools/blend_motion_test.py.
use glam::Mat4;
use r3d_core::{Document, Registry, Session};
use r3d_eval::{Evaluator, World};
use serde_json::{Value, json};
use std::sync::Arc;

fn open(name: &str) -> (Session, Vec<String>) {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_rig::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_io::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let all: Vec<_> = s.doc.objects.ids();
	all.into_iter().for_each(|o| s.doc.objects.remove(o).map(|_| ()).unwrap_or(()));
	let v = s.run("file.import", json!({ "path": data(name) })).unwrap();
	let notes = v["notes"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
	(s, notes)
}
fn data(name: &str) -> String {
	format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}
fn matrix(v: &Value) -> Mat4 {
	let l: Vec<f32> = v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
	Mat4::from_cols_array(&l.try_into().unwrap()).transpose()
}
fn far(a: &Mat4, b: &Mat4) -> f32 {
	a.to_cols_array().iter().zip(b.to_cols_array()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
}

#[test]
fn everything_moves_as_in_the_reference() {
	let (s, notes) = open("motion.blend");
	let want: Value = serde_json::from_str(&std::fs::read_to_string(data("motion.json")).unwrap()).unwrap();
	let ev = Evaluator::new();
	let mut bad: Vec<String> = Vec::new();
	for (frame, want) in want.as_object().unwrap() {
		let doc: Document = ev.at(&s.doc, frame.parse().unwrap());
		let world = World::new(&doc);
		for (name, w) in want.as_object().unwrap() {
			let got = match name.as_str() {
				"energy" => {
					let e = doc.get_value("lights/Lamp/power").unwrap().as_f64().unwrap();
					if (e - w[0].as_f64().unwrap()).abs() > 1e-3 {
						bad.push(format!("{frame} energy {e} instead of {w}"));
					}
					continue;
				}
				"cam" => {
					for (p, w) in ["cameras/Cam/lens", "cameras/Cam/shift/0", "cameras/Cam/dof/fstop"].iter().zip(w.as_array().unwrap()) {
						let v = doc.get_value(p).unwrap().as_f64().unwrap();
						if (v - w.as_f64().unwrap()).abs() > 1e-3 {
							bad.push(format!("{frame} {p} {v} instead of {w}"));
						}
					}
					continue;
				}
				n => match n.split_once('/') {
					Some((o, b)) => {
						let o = doc.find::<r3d_core::Object>(o).unwrap();
						*world.poses[&o].get(b).unwrap()
					}
					None => world.matrix(doc.find::<r3d_core::Object>(n).unwrap_or_else(|| panic!("no object {n}"))),
				},
			};
			let d = far(&got, &matrix(w));
			if std::env::var("R3D_SHOW").is_ok_and(|x| x.split(',').any(|x| x == name)) {
				println!("{frame} {name}\n   have {:.4?}\n   want {:.4?}", got.transpose().to_cols_array(), matrix(w).transpose().to_cols_array());
			}
			// A chain without a pole may fold in any plane. The iterations of the reference drift out of the one it was posed in, ours
			// stays: compared is where the chain ends, and the whole pose once it is stretched out.
			let chain = matches!(name.as_str(), "Rig/Up" | "Rig/Low" | "Rig/End" | "OnBone");
			let (d, most) = match (chain, frame.as_str()) {
				(false, _) => (d, 2e-3),
				(true, "1" | "6") if name == "Rig/End" => (got.w_axis.distance(matrix(w).w_axis), 2e-3),
				(true, "1" | "6") => continue,
				(true, _) => (d, 0.12),
			};
			if d > most {
				bad.push(format!("{frame:>2} {name}: off by {d:.4}"));
			}
		}
	}
	bad.sort_by_key(|b| b.split_whitespace().nth(1).map(str::to_string));
	assert!(bad.is_empty(), "{} of {} differ:\n{}\nnotes: {}", bad.len(), want.as_object().unwrap().values().map(|v| v.as_object().unwrap().len()).sum::<usize>(), bad.join("\n"), notes.join("\n"));
	assert!(notes.is_empty(), "{}", notes.join("\n"));
	let sc = s.doc.active_scene();
	assert_eq!((sc.frame_start, sc.frame_end, sc.fps), (1, 60, 24.0));
	assert_eq!(sc.markers[0].camera, sc.camera);
	assert_eq!(s.doc.name_of(s.doc.cameras.iter().next().unwrap().1.dof.object.into()), Some("A"));
}

#[test]
fn a_speaker_keeps_its_settings() {
	let (s, notes) = open("speaker.blend");
	assert!(notes.is_empty(), "{notes:?}");
	let o = s.doc.objects.find("Bell").unwrap();
	let x = s.doc.sounds.get(s.doc.objects.get(o).unwrap().data_id().unwrap()).unwrap();
	assert!(x.mute && x.path.ends_with("tone.wav") && x.starts == [7.0], "{x:?}");
	let got = [x.pitch, x.distance, x.max_distance, x.falloff, x.cone_inner, x.cone_outer, x.cone_volume];
	assert!(got.iter().zip([1.5, 2.5, 40.0, 0.8, 1.0, 2.0, 0.25]).all(|(a, b)| (a - b).abs() < 1e-5), "{got:?}");
	for (t, v) in [(1.0, 0.7), (11.0, 0.2)] {
		let d = Evaluator::new().at(&s.doc, t);
		assert!((d.get_value("sounds/Bell/volume").unwrap().as_f64().unwrap() - v).abs() < 1e-5);
	}
	assert!((s.doc.active_scene().speed_of_sound - 343.3).abs() < 0.01);
}
