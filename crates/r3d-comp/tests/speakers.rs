//! Sounds of objects, heard from the camera.
mod common;
use common::*;
use r3d_comp::seq;
use r3d_core::*;
use serde_json::json;
use std::sync::LazyLock;

const RATE: u32 = 48000;
/// Left and right of some frames.
fn hear(s: &Session, from: f64, to: f64) -> Vec<[f32; 2]> {
	let (v, problems) = seq::sound(&s.doc, from..to, RATE, None);
	assert!(problems.is_empty(), "{problems:?}");
	v.as_chunks::<2>().0.to_vec()
}
fn loud(v: &[[f32; 2]]) -> [f32; 2] {
	[0, 1].map(|e| (v.iter().map(|p| p[e] * p[e]).sum::<f32>() / v.len() as f32).sqrt())
}
fn pitch(v: &[[f32; 2]]) -> f32 {
	v.windows(2).filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0).count() as f32 / (v.len() as f32 / RATE as f32)
}
/// Three seconds of a 500 Hz tone with a mean of 0.5 / sqrt 2. Written once: the tests run side by side, and one must not read
/// what another has just begun.
fn tone() -> String {
	static TONE: LazyLock<String> = LazyLock::new(|| {
		let p = dir().join("speaker tone.wav");
		r3d_video::write_wav(&p, RATE, 1, &(0..144000).map(|i| (i as f32 / 96.0 * std::f32::consts::TAU).sin() * 0.5).collect::<Vec<_>>(), 32).unwrap();
		text(&p)
	});
	TONE.clone()
}
/// A camera in the middle that looks along +Y, and a speaker.
fn scene(at: [f32; 3]) -> Session {
	let mut s = session();
	run(&mut s, "object.add_camera", json!({ "name": "Ear", "rotation": [90, 0, 0], "active": true }));
	run(&mut s, "object.add_speaker", json!({ "path": tone(), "name": "Bell", "location": at, "starts": [1] }));
	s
}
const FULL: f32 = 0.353_55;

#[test]
fn nearer_is_louder_and_both_ears_hear_the_side() {
	let mut s = scene([0.0, 2.0, 0.0]);
	assert!(seq::heard(&s.doc));
	let v = loud(&hear(&s, 5.0, 15.0));
	// in front: the same for both ears, half as loud at twice the distance
	let want = FULL * 0.5 * std::f32::consts::FRAC_1_SQRT_2;
	assert!((v[0] - want).abs() < 1e-3 && (v[1] - want).abs() < 1e-3, "{v:?}");
	run(&mut s, "prop.set", json!({ "path": "objects/Bell/location", "value": [3, 0, 0] }));
	let v = loud(&hear(&s, 5.0, 15.0));
	assert!(v[1] > v[0] * 8.0 && ((v[0] * v[0] + v[1] * v[1]).sqrt() - FULL / 3.0).abs() < 1e-3, "{v:?}");
	// between front and right: measured in the reference as 0.382 and 0.922
	run(&mut s, "prop.set", json!({ "path": "objects/Bell/location", "value": [1, 1, 0] }));
	run(&mut s, "prop.set", json!({ "path": "sounds/Bell/falloff", "value": 0.0 }));
	let v = loud(&hear(&s, 5.0, 15.0)).map(|v| v / FULL);
	assert!((v[0] - 0.382).abs() < 2e-3 && (v[1] - 0.923).abs() < 2e-3, "{v:?}");
	run(&mut s, "prop.set", json!({ "path": "objects/Bell/location", "value": [3, 0, 0] }));
	run(&mut s, "prop.set", json!({ "path": "sounds/Bell/falloff", "value": 1.0 }));
	// the head turned round
	run(&mut s, "prop.set", json!({ "path": "objects/Ear/rotation_euler", "value": [std::f32::consts::FRAC_PI_2, 0, std::f32::consts::PI] }));
	let v = loud(&hear(&s, 5.0, 15.0));
	assert!(v[0] > v[1] * 8.0, "{v:?}");
	for (k, want) in [("falloff", 1.0), ("max_distance", 0.5)] {
		// both ways it is heard at half or full strength
		run(&mut s, "prop.set", json!({ "path": format!("sounds/Bell/{k}"), "value": if k == "falloff" { 0.0 } else { 2.0 } }));
		let v = loud(&hear(&s, 5.0, 15.0));
		assert!(((v[0] * v[0] + v[1] * v[1]).sqrt() - FULL * want).abs() < 2e-3, "{k} {v:?}");
		run(&mut s, "prop.set", json!({ "path": "sounds/Bell/falloff", "value": 1.0 }));
	}
	run(&mut s, "prop.set", json!({ "path": "sounds/Bell/mute", "value": true }));
	assert_eq!(loud(&hear(&s, 5.0, 15.0)), [0.0; 2]);
}

#[test]
fn a_cone_points_the_sound() {
	// it lies in front of the camera and speaks towards it: -Z of the speaker looks along -Y
	let mut s = scene([0.0, 1.0, 0.0]);
	run(&mut s, "prop.set", json!({ "path": "objects/Bell/rotation_euler", "value": [-std::f32::consts::FRAC_PI_2, 0, 0] }));
	for (k, v) in [("cone_inner", 1.0), ("cone_outer", 2.0), ("cone_volume", 0.1)] {
		run(&mut s, "prop.set", json!({ "path": format!("sounds/Bell/{k}"), "value": v }));
	}
	let full = loud(&hear(&s, 5.0, 10.0))[0];
	assert!((full - FULL * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3);
	run(&mut s, "prop.set", json!({ "path": "objects/Bell/rotation_euler", "value": [std::f32::consts::FRAC_PI_2, 0, 0] }));
	assert!((loud(&hear(&s, 5.0, 10.0))[0] / full - 0.1).abs() < 1e-3);
	run(&mut s, "prop.set", json!({ "path": "objects/Bell/rotation_euler", "value": [-std::f32::consts::FRAC_PI_2 + 0.75, 0, 0] }));
	assert!((loud(&hear(&s, 5.0, 10.0))[0] / full - 0.55).abs() < 5e-3);
}

#[test]
fn what_comes_nearer_sounds_higher() {
	let mut s = scene([0.0, 100.0, 0.0]);
	run(&mut s, "prop.set", json!({ "path": "sounds/Bell/falloff", "value": 0.0 }));
	// 34.3 metres a second at 24 frames a second
	let fps = s.doc.active_scene().fps;
	let bell = s.doc.objects.find("Bell").unwrap();
	r3d_2d::keys::set(&mut s.doc, bell, "location/1", &[(1.0, 100.0, "linear"), (1.0 + fps * 2.0, 100.0 - 68.6, "linear")]);
	let f = 1.0 + fps;
	let v = hear(&s, f - 5.0, f + 5.0);
	assert!((pitch(&v) - 550.0).abs() < 3.0, "{}", pitch(&v));
	// no clicks where frames and steps meet
	let bend = v.windows(3).map(|w| (w[0][0] - 2.0 * w[1][0] + w[2][0]).abs()).fold(0.0, f32::max);
	let most = 0.5 * std::f32::consts::FRAC_1_SQRT_2 * (std::f32::consts::TAU * 550.0 / RATE as f32).powi(2);
	assert!(bend < most * 1.1, "{bend} {most}");
	s.doc.active_scene_mut().doppler = 0.0;
	assert!((pitch(&hear(&s, f - 5.0, f + 5.0)) - 500.0).abs() < 3.0);
	run(&mut s, "prop.set", json!({ "path": "sounds/Bell/pitch", "value": 2.0 }));
	assert!((pitch(&hear(&s, 5.0, 15.0)) - 1000.0).abs() < 6.0);
}

#[test]
fn ticks_and_loops() {
	let p = dir().join("tick.wav");
	r3d_video::write_wav(&p, RATE, 1, &(0..480).map(|i| if i < 240 { 0.5 } else { -0.5 }).collect::<Vec<f32>>(), 32).unwrap();
	let mut s = session();
	run(&mut s, "object.add_camera", json!({ "name": "Ear", "rotation": [90, 0, 0], "active": true }));
	run(&mut s, "object.add_speaker", json!({ "path": text(&p), "location": [0, 1, 0], "starts": [2, 4, 9.5] }));
	let per = RATE as f64 / s.doc.active_scene().fps;
	let v = hear(&s, 1.0, 12.0);
	let on: Vec<usize> = (1..v.len()).filter(|i| v[*i][0].abs() > 0.1 && v[i - 1][0].abs() <= 0.1).collect();
	assert_eq!(on, [per, per * 3.0, per * 8.5].map(|x| x as usize));
	// round and round without a hole
	run(&mut s, "prop.set", json!({ "path": "sounds/tick/cyclic", "value": true }));
	let v = hear(&s, 2.0, 12.0);
	assert!(v.iter().enumerate().all(|(i, p)| (p[0] - if i % 480 < 240 { 0.353_55 } else { -0.353_55 }).abs() < 1e-3));
	// the sequencer switched off, or a strip that films the scene
	s.doc.active_scene_mut().render.use_sequencer = false;
	assert!(seq::heard(&s.doc));
	let inner = s.doc.scene;
	let outer = s.doc.add(Scene { name: "Outer".into(), fps: s.doc.active_scene().fps, ..Default::default() });
	s.doc.scene = outer;
	assert!(!seq::heard(&s.doc));
	let name = s.doc.get(inner).unwrap().name.clone();
	s.doc.scenes.get_mut(inner).unwrap().frame_start = 2;
	run(&mut s, "strip.add", json!({ "kind": "scene", "source": name, "frame": 101 }));
	let v = hear(&s, 101.0, 104.0);
	assert!(v.iter().enumerate().all(|(i, p)| (p[1] - if i % 480 < 240 { 0.353_55 } else { -0.353_55 }).abs() < 1e-3), "{:?}", &v[..4]);
}
